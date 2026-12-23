use std::sync::Arc;

use async_trait::async_trait;
use rustok_events::RbacArtifactPermissionEvent;
use rustok_rbac::{
    ArtifactPermissionAssignmentError, ArtifactPermissionAssignmentScope,
    ArtifactPermissionEventPublisher, ArtifactRolePermissionAssignmentCommand,
    RbacArtifactPermissionAssignmentService,
};
use sea_orm::{ConnectionTrait, Database, DatabaseConnection, DatabaseTransaction, Statement};
use uuid::Uuid;

#[derive(Clone)]
struct SqliteArtifactPermissionEventPublisher {
    fail: bool,
}

#[async_trait]
impl ArtifactPermissionEventPublisher for SqliteArtifactPermissionEventPublisher {
    async fn publish_assignment_changed(
        &self,
        transaction: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Uuid,
        event: RbacArtifactPermissionEvent,
    ) -> Result<(), ArtifactPermissionAssignmentError> {
        if self.fail {
            return Err(ArtifactPermissionAssignmentError::Database(
                "test publisher rejected the event".to_string(),
            ));
        }

        let event_type = event.event_type();
        let schema_version = event.schema_version();
        let RbacArtifactPermissionEvent::AssignmentChanged {
            operation_id,
            artifact_permission_id,
            role_id,
            installation_id,
            permission_key,
            granted,
        } = event;
        transaction
            .execute_raw(Statement::from_sql_and_values(
                transaction.get_database_backend(),
                "INSERT INTO rbac_artifact_permission_events (operation_id, tenant_id, actor_id, artifact_permission_id, role_id, installation_id, permission_key, granted, event_type, schema_version) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                vec![
                    operation_id.into(),
                    tenant_id.into(),
                    actor_id.into(),
                    artifact_permission_id.into(),
                    role_id.into(),
                    installation_id.into(),
                    permission_key.into(),
                    granted.into(),
                    event_type.into(),
                    i32::from(schema_version).into(),
                ],
            ))
            .await
            .map_err(|error| ArtifactPermissionAssignmentError::Database(error.to_string()))?;
        Ok(())
    }
}

async fn setup_database() -> DatabaseConnection {
    let db = Database::connect("sqlite::memory:")
        .await
        .expect("connect sqlite");
    db.execute_unprepared("PRAGMA foreign_keys = ON")
        .await
        .expect("enable SQLite foreign keys");
    for statement in [
        "CREATE TABLE rbac_invalidation_state (scope TEXT PRIMARY KEY, generation BIGINT NOT NULL, updated_at TEXT NOT NULL)",
        "INSERT INTO rbac_invalidation_state (scope, generation, updated_at) VALUES ('permissions', 0, CURRENT_TIMESTAMP)",
        "CREATE TABLE roles (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, UNIQUE (tenant_id, id))",
        "CREATE TABLE tenants (id TEXT PRIMARY KEY, is_active BOOLEAN NOT NULL DEFAULT TRUE)",
        "CREATE TABLE users (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'active', UNIQUE (tenant_id, id))",
        "CREATE TABLE user_roles (user_id TEXT NOT NULL, role_id TEXT NOT NULL)",
        "CREATE TABLE rbac_artifact_permission_installations (installation_id TEXT PRIMARY KEY, scope_key TEXT NOT NULL, module_slug TEXT NOT NULL, release_digest TEXT NOT NULL, registered_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, UNIQUE (installation_id, scope_key, module_slug, release_digest))",
        "CREATE TABLE rbac_artifact_permission_definitions (id TEXT PRIMARY KEY, scope_key TEXT NOT NULL, installation_id TEXT NOT NULL, module_slug TEXT NOT NULL, release_digest TEXT NOT NULL, permission_key TEXT NOT NULL, registered_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, FOREIGN KEY (installation_id, scope_key, module_slug, release_digest) REFERENCES rbac_artifact_permission_installations (installation_id, scope_key, module_slug, release_digest) ON UPDATE RESTRICT ON DELETE RESTRICT, UNIQUE (id, scope_key), UNIQUE (scope_key, installation_id, permission_key))",
        "CREATE TABLE rbac_artifact_role_permissions (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, role_id TEXT NOT NULL, artifact_permission_id TEXT NOT NULL, permission_scope_key TEXT NOT NULL, granted_by_actor_id TEXT NOT NULL, granted_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, CHECK (permission_scope_key = 'platform' OR permission_scope_key = 'tenant:' || tenant_id), FOREIGN KEY (tenant_id, role_id) REFERENCES roles (tenant_id, id) ON UPDATE RESTRICT ON DELETE RESTRICT, FOREIGN KEY (tenant_id, granted_by_actor_id) REFERENCES users (tenant_id, id) ON UPDATE RESTRICT ON DELETE RESTRICT, FOREIGN KEY (artifact_permission_id, permission_scope_key) REFERENCES rbac_artifact_permission_definitions (id, scope_key) ON UPDATE RESTRICT ON DELETE RESTRICT, UNIQUE (tenant_id, role_id, artifact_permission_id))",
        "CREATE TABLE rbac_artifact_role_permission_operations (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, idempotency_key TEXT NOT NULL, role_id TEXT NOT NULL, artifact_permission_id TEXT NOT NULL, permission_scope_key TEXT NOT NULL, actor_id TEXT NOT NULL, granted BOOLEAN NOT NULL, applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, CHECK (permission_scope_key = 'platform' OR permission_scope_key = 'tenant:' || tenant_id), FOREIGN KEY (tenant_id, role_id) REFERENCES roles (tenant_id, id) ON UPDATE RESTRICT ON DELETE RESTRICT, FOREIGN KEY (tenant_id, actor_id) REFERENCES users (tenant_id, id) ON UPDATE RESTRICT ON DELETE RESTRICT, FOREIGN KEY (artifact_permission_id, permission_scope_key) REFERENCES rbac_artifact_permission_definitions (id, scope_key) ON UPDATE RESTRICT ON DELETE RESTRICT, UNIQUE (tenant_id, idempotency_key))",
        "CREATE TABLE rbac_artifact_permission_events (operation_id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, actor_id TEXT NOT NULL, artifact_permission_id TEXT NOT NULL, role_id TEXT NOT NULL, installation_id TEXT NOT NULL, permission_key TEXT NOT NULL, granted BOOLEAN NOT NULL, event_type TEXT NOT NULL, schema_version INTEGER NOT NULL)",
    ] {
        db.execute_unprepared(statement)
            .await
            .expect("create RBAC fixture table");
    }
    use rustok_core::module::MigrationSource;
    let migration = rustok_rbac::RbacModule
        .migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20261127_000017_couple_artifact_grant_generation")
        .expect("artifact grant generation migration registered");
    migration
        .up(&sea_orm_migration::SchemaManager::new(&db))
        .await
        .unwrap();
    let migration = rustok_rbac::RbacModule
        .migrations()
        .into_iter()
        .find(|migration| {
            migration.name() == "m20261127_000206_preserve_artifact_operation_witnesses"
        })
        .expect("operation witness migration registered");
    migration
        .up(&sea_orm_migration::SchemaManager::new(&db))
        .await
        .unwrap();
    db
}

async fn insert_role_and_actor(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    role_id: Uuid,
    actor_id: Uuid,
) {
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT OR IGNORE INTO tenants (id) VALUES (?1)",
        [tenant_id.to_string().into()],
    ))
    .await
    .unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO roles (id, tenant_id) VALUES (?1, ?2)",
        vec![role_id.to_string().into(), tenant_id.to_string().into()],
    ))
    .await
    .expect("insert role");
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO users (id, tenant_id) VALUES (?1, ?2)",
        vec![actor_id.to_string().into(), tenant_id.to_string().into()],
    ))
    .await
    .expect("insert actor");
}

async fn insert_definition(
    db: &DatabaseConnection,
    scope_key: &str,
    installation_id: Uuid,
    permission_key: &str,
) -> Uuid {
    let artifact_permission_id = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO rbac_artifact_permission_installations (installation_id, scope_key, module_slug, release_digest) VALUES (?1, ?2, ?3, ?4) ON CONFLICT (installation_id) DO NOTHING",
        vec![
            installation_id.to_string().into(),
            scope_key.into(),
            "sample".into(),
            "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        ],
    ))
    .await
    .expect("insert artifact permission installation identity");
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO rbac_artifact_permission_definitions (id, scope_key, installation_id, module_slug, release_digest, permission_key) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        vec![
            artifact_permission_id.to_string().into(),
            scope_key.into(),
            installation_id.to_string().into(),
            "sample".into(),
            "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            permission_key.into(),
        ],
    ))
    .await
    .expect("insert artifact permission definition");
    artifact_permission_id
}

async fn insert_corrupt_parallel_definition(
    db: &DatabaseConnection,
    scope_key: &str,
    installation_id: Uuid,
    permission_key: &str,
) -> Uuid {
    db.execute_unprepared("PRAGMA foreign_keys = OFF")
        .await
        .expect("disable foreign keys for corruption fixture");
    let artifact_permission_id = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO rbac_artifact_permission_definitions (id, scope_key, installation_id, module_slug, release_digest, permission_key) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        vec![
            artifact_permission_id.to_string().into(),
            scope_key.into(),
            installation_id.to_string().into(),
            "sample".into(),
            "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            permission_key.into(),
        ],
    ))
    .await
    .expect("insert corrupt parallel definition");
    db.execute_unprepared("PRAGMA foreign_keys = ON")
        .await
        .expect("restore foreign keys after corruption fixture");
    artifact_permission_id
}

#[allow(clippy::too_many_arguments)]
fn command(
    tenant_id: Uuid,
    role_id: Uuid,
    scope: ArtifactPermissionAssignmentScope,
    installation_id: Uuid,
    permission_key: &str,
    actor_id: Uuid,
    granted: bool,
    idempotency_key: &str,
) -> ArtifactRolePermissionAssignmentCommand {
    ArtifactRolePermissionAssignmentCommand {
        tenant_id,
        role_id,
        scope,
        installation_id,
        permission_key: permission_key.to_string(),
        actor_id,
        granted,
        idempotency_key: idempotency_key.to_string(),
    }
}

async fn table_count(db: &DatabaseConnection, table: &str) -> i64 {
    db.query_one_raw(Statement::from_string(
        db.get_database_backend(),
        format!("SELECT COUNT(*) AS count FROM {table}"),
    ))
    .await
    .expect("count table")
    .expect("count row")
    .try_get("", "count")
    .expect("decode count")
}

async fn event_grants(db: &DatabaseConnection) -> Vec<bool> {
    db.query_all_raw(Statement::from_string(
        db.get_database_backend(),
        "SELECT granted FROM rbac_artifact_permission_events ORDER BY rowid".to_string(),
    ))
    .await
    .expect("load published events")
    .into_iter()
    .map(|row| row.try_get("", "granted").expect("decode granted"))
    .collect()
}

#[tokio::test]
async fn only_state_changes_publish_artifact_permission_events() {
    let db = setup_database().await;
    let tenant_id = Uuid::new_v4();
    let role_id = Uuid::new_v4();
    let installation_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let permission_key = "sample.events.handle";
    insert_role_and_actor(&db, tenant_id, role_id, actor_id).await;
    let artifact_permission_id = insert_definition(
        &db,
        &format!("tenant:{tenant_id}"),
        installation_id,
        permission_key,
    )
    .await;

    let service = RbacArtifactPermissionAssignmentService::new(
        db.clone(),
        Arc::new(SqliteArtifactPermissionEventPublisher { fail: false }),
    );
    let grant = command(
        tenant_id,
        role_id,
        ArtifactPermissionAssignmentScope::Tenant,
        installation_id,
        permission_key,
        actor_id,
        true,
        "grant-1",
    );

    assert!(service.assign(grant.clone()).await.expect("grant").applied);
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        2
    );
    assert!(!service.assign(grant).await.expect("exact retry").applied);
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        2
    );
    assert!(
        service
            .assign(command(
                tenant_id,
                role_id,
                ArtifactPermissionAssignmentScope::Tenant,
                installation_id,
                permission_key,
                actor_id,
                true,
                "grant-confirmation",
            ))
            .await
            .expect("grant state confirmation")
            .applied
    );
    assert_eq!(event_grants(&db).await, vec![true]);
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        2
    );
    let persisted_scope: String = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT permission_scope_key FROM rbac_artifact_role_permissions LIMIT 1".to_string(),
        ))
        .await
        .expect("query grant")
        .expect("grant row")
        .try_get("", "permission_scope_key")
        .expect("decode permission scope");
    assert_eq!(persisted_scope, format!("tenant:{tenant_id}"));

    let event_permission_id: Uuid = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT artifact_permission_id FROM rbac_artifact_permission_events LIMIT 1"
                .to_string(),
        ))
        .await
        .expect("query event")
        .expect("event row")
        .try_get("", "artifact_permission_id")
        .expect("decode artifact permission identity");
    assert_eq!(event_permission_id, artifact_permission_id);

    assert!(
        service
            .assign(command(
                tenant_id,
                role_id,
                ArtifactPermissionAssignmentScope::Tenant,
                installation_id,
                permission_key,
                actor_id,
                false,
                "revoke-1",
            ))
            .await
            .expect("revoke")
            .applied
    );
    assert!(
        service
            .assign(command(
                tenant_id,
                role_id,
                ArtifactPermissionAssignmentScope::Tenant,
                installation_id,
                permission_key,
                actor_id,
                false,
                "revoke-confirmation",
            ))
            .await
            .expect("revoke state confirmation")
            .applied
    );
    assert_eq!(event_grants(&db).await, vec![true, false]);
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        3
    );
}

#[tokio::test]
async fn explicit_scope_mutation_does_not_shadow_platform_or_tenant_definition() {
    let db = setup_database().await;
    let tenant_id = Uuid::new_v4();
    let role_id = Uuid::new_v4();
    let installation_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let permission_key = "sample.events.handle";
    insert_role_and_actor(&db, tenant_id, role_id, actor_id).await;
    let platform_permission_id =
        insert_definition(&db, "platform", installation_id, permission_key).await;
    let tenant_permission_id = insert_corrupt_parallel_definition(
        &db,
        &format!("tenant:{tenant_id}"),
        installation_id,
        permission_key,
    )
    .await;
    let service = RbacArtifactPermissionAssignmentService::new(
        db.clone(),
        Arc::new(SqliteArtifactPermissionEventPublisher { fail: false }),
    );

    for (scope, idempotency_key) in [
        (
            ArtifactPermissionAssignmentScope::Platform,
            "grant-platform",
        ),
        (ArtifactPermissionAssignmentScope::Tenant, "grant-tenant"),
    ] {
        service
            .assign(command(
                tenant_id,
                role_id,
                scope,
                installation_id,
                permission_key,
                actor_id,
                true,
                idempotency_key,
            ))
            .await
            .expect("grant explicit permission scope");
    }
    assert_eq!(table_count(&db, "rbac_artifact_role_permissions").await, 2);

    service
        .assign(command(
            tenant_id,
            role_id,
            ArtifactPermissionAssignmentScope::Platform,
            installation_id,
            permission_key,
            actor_id,
            false,
            "revoke-platform",
        ))
        .await
        .expect("revoke explicit platform scope");
    let remaining_id_text: String = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT artifact_permission_id FROM rbac_artifact_role_permissions LIMIT 1".to_string(),
        ))
        .await
        .expect("query remaining grant")
        .expect("remaining grant")
        .try_get("", "artifact_permission_id")
        .expect("decode remaining identity text");
    let remaining_id = Uuid::parse_str(&remaining_id_text).expect("parse remaining identity");
    assert_eq!(remaining_id, tenant_permission_id);
    assert_ne!(remaining_id, platform_permission_id);

    service
        .assign(command(
            tenant_id,
            role_id,
            ArtifactPermissionAssignmentScope::Tenant,
            installation_id,
            permission_key,
            actor_id,
            false,
            "revoke-tenant",
        ))
        .await
        .expect("revoke explicit tenant scope");
    assert_eq!(table_count(&db, "rbac_artifact_role_permissions").await, 0);
    assert_eq!(event_grants(&db).await, vec![true, true, false, false]);
}

#[tokio::test]
async fn publication_failure_rolls_back_grant_and_idempotency_receipt() {
    let db = setup_database().await;
    let tenant_id = Uuid::new_v4();
    let role_id = Uuid::new_v4();
    let installation_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let permission_key = "sample.events.handle";
    insert_role_and_actor(&db, tenant_id, role_id, actor_id).await;
    insert_definition(
        &db,
        &format!("tenant:{tenant_id}"),
        installation_id,
        permission_key,
    )
    .await;

    let service = RbacArtifactPermissionAssignmentService::new(
        db.clone(),
        Arc::new(SqliteArtifactPermissionEventPublisher { fail: true }),
    );
    let error = service
        .assign(command(
            tenant_id,
            role_id,
            ArtifactPermissionAssignmentScope::Tenant,
            installation_id,
            permission_key,
            actor_id,
            true,
            "grant-without-publication",
        ))
        .await
        .expect_err("publisher failure must fail closed");

    assert!(matches!(
        error,
        ArtifactPermissionAssignmentError::Database(_)
    ));
    assert_eq!(table_count(&db, "rbac_artifact_role_permissions").await, 0);
    assert_eq!(
        table_count(&db, "rbac_artifact_role_permission_operations").await,
        0
    );
    assert_eq!(table_count(&db, "rbac_artifact_permission_events").await, 0);
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn suppressed_grant_and_revoke_do_not_consume_operation_key() {
    let db = setup_database().await;
    let tenant = Uuid::new_v4();
    let role = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let installation = Uuid::new_v4();
    let key = "sample.events.handle";
    insert_role_and_actor(&db, tenant, role, actor).await;
    insert_definition(&db, &format!("tenant:{tenant}"), installation, key).await;
    let service = RbacArtifactPermissionAssignmentService::new(
        db.clone(),
        Arc::new(SqliteArtifactPermissionEventPublisher { fail: false }),
    );

    for (granted, action, previous_count, generation, idempotency_key) in [
        (true, "INSERT", 0_i64, 1_u64, "suppressed-grant"),
        (false, "DELETE", 1_i64, 2_u64, "suppressed-revoke"),
    ] {
        db.execute_unprepared(&format!(
            "CREATE TRIGGER suppress_grant_effect BEFORE {action}
             ON rbac_artifact_role_permissions BEGIN SELECT RAISE(IGNORE); END"
        ))
        .await
        .unwrap();
        let request = command(
            tenant,
            role,
            ArtifactPermissionAssignmentScope::Tenant,
            installation,
            key,
            actor,
            granted,
            idempotency_key,
        );
        let error = service.assign(request.clone()).await.unwrap_err();
        assert!(
            error.to_string().contains("did not affect exactly one row"),
            "{error}"
        );
        assert_eq!(
            table_count(&db, "rbac_artifact_role_permissions").await,
            previous_count
        );
        assert_eq!(
            table_count(&db, "rbac_artifact_role_permission_operations").await,
            previous_count
        );
        assert_eq!(
            table_count(&db, "rbac_artifact_operation_witnesses").await,
            previous_count
        );
        assert_eq!(
            table_count(&db, "rbac_artifact_permission_events").await,
            previous_count
        );
        assert_eq!(
            rustok_rbac::read_permission_invalidation_generation(&db)
                .await
                .unwrap(),
            generation
        );

        db.execute_unprepared("DROP TRIGGER suppress_grant_effect")
            .await
            .unwrap();
        assert!(service.assign(request.clone()).await.unwrap().applied);
        assert!(!service.assign(request).await.unwrap().applied);
    }
    assert_eq!(table_count(&db, "rbac_artifact_role_permissions").await, 0);
    assert_eq!(
        table_count(&db, "rbac_artifact_role_permission_operations").await,
        2
    );
    assert_eq!(event_grants(&db).await, vec![true, false]);
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        3
    );
}

#[tokio::test]
async fn suppressed_operation_witness_rolls_back_receipt_and_grant() {
    let db = setup_database().await;
    let tenant = Uuid::new_v4();
    let role = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let installation = Uuid::new_v4();
    let key = "sample.events.handle";
    insert_role_and_actor(&db, tenant, role, actor).await;
    insert_definition(&db, &format!("tenant:{tenant}"), installation, key).await;
    let service = RbacArtifactPermissionAssignmentService::new(
        db.clone(),
        Arc::new(SqliteArtifactPermissionEventPublisher { fail: false }),
    );
    let request = command(
        tenant,
        role,
        ArtifactPermissionAssignmentScope::Tenant,
        installation,
        key,
        actor,
        true,
        "suppressed-witness",
    );
    let initial = rustok_rbac::read_permission_invalidation_generation(&db)
        .await
        .unwrap();
    db.execute_unprepared(
        "CREATE TRIGGER suppress_operation_witness BEFORE INSERT ON rbac_artifact_operation_witnesses
         BEGIN SELECT RAISE(IGNORE); END",
    ).await.unwrap();
    let error = service.assign(request.clone()).await.unwrap_err();
    assert!(
        error.to_string().contains("no permanent witness"),
        "{error}"
    );
    for table in [
        "rbac_artifact_role_permissions",
        "rbac_artifact_role_permission_operations",
        "rbac_artifact_operation_witnesses",
        "rbac_artifact_permission_events",
    ] {
        assert_eq!(table_count(&db, table).await, 0, "{table}");
    }
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        initial
    );
    db.execute_unprepared("DROP TRIGGER suppress_operation_witness")
        .await
        .unwrap();
    assert!(service.assign(request.clone()).await.unwrap().applied);
    assert!(!service.assign(request.clone()).await.unwrap().applied);
    // Model damaged storage after privileged maintenance. A receipt without
    // its permanent witness is not an authoritative completed replay.
    db.execute_unprepared(
        "DROP TRIGGER rbac_artifact_operation_witness_no_delete;
         DELETE FROM rbac_artifact_operation_witnesses",
    )
    .await
    .unwrap();
    let error = service.assign(request).await.unwrap_err();
    assert!(
        error.to_string().contains("no permanent witness"),
        "{error}"
    );
    assert_eq!(table_count(&db, "rbac_artifact_permission_events").await, 1);
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        initial + 1
    );
}

#[tokio::test]
async fn missing_generation_rolls_back_artifact_grant_and_receipt() {
    let db = setup_database().await;
    let tenant_id = Uuid::new_v4();
    let role_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let installation_id = Uuid::new_v4();
    let permission_key = "sample.events.handle";
    insert_role_and_actor(&db, tenant_id, role_id, actor_id).await;
    insert_definition(
        &db,
        &format!("tenant:{tenant_id}"),
        installation_id,
        permission_key,
    )
    .await;
    db.execute_unprepared("DELETE FROM rbac_invalidation_state")
        .await
        .unwrap();
    let service = RbacArtifactPermissionAssignmentService::new(
        db.clone(),
        Arc::new(SqliteArtifactPermissionEventPublisher { fail: false }),
    );
    assert!(matches!(
        service
            .assign(command(
                tenant_id,
                role_id,
                ArtifactPermissionAssignmentScope::Tenant,
                installation_id,
                permission_key,
                actor_id,
                true,
                "missing-generation",
            ))
            .await,
        Err(ArtifactPermissionAssignmentError::Database(_))
    ));
    assert_eq!(table_count(&db, "rbac_artifact_role_permissions").await, 0);
    assert_eq!(
        table_count(&db, "rbac_artifact_role_permission_operations").await,
        0
    );
    assert_eq!(table_count(&db, "rbac_artifact_permission_events").await, 0);
}

#[tokio::test]
async fn fenced_artifact_keys_require_exact_scope_release_and_membership() {
    use rustok_rbac::SeaOrmArtifactPermissionAuthorizer;
    use sea_orm::TransactionTrait;

    let db = setup_database().await;
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let role = Uuid::new_v4();
    let installation = Uuid::new_v4();
    let permission = "sample.events.handle";
    let digest = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    insert_role_and_actor(&db, tenant, role, actor).await;
    insert_definition(&db, &format!("tenant:{tenant}"), installation, permission).await;
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO user_roles (user_id, role_id) VALUES (?1, ?2)",
        [actor.to_string().into(), role.to_string().into()],
    ))
    .await
    .unwrap();
    let service = RbacArtifactPermissionAssignmentService::new(
        db.clone(),
        Arc::new(SqliteArtifactPermissionEventPublisher { fail: false }),
    );
    service
        .assign(command(
            tenant,
            role,
            ArtifactPermissionAssignmentScope::Tenant,
            installation,
            permission,
            actor,
            true,
            "runtime-grant",
        ))
        .await
        .unwrap();
    let tx = db.begin().await.unwrap();
    // Capture a real trigger-backed witness, not a synthetic revision.
    let (keys, admitted_generation) =
        SeaOrmArtifactPermissionAuthorizer::authorized_keys_with_generation_on(
            &tx,
            tenant,
            actor,
            installation,
            ArtifactPermissionAssignmentScope::Tenant,
            "sample",
            digest,
        )
        .await
        .unwrap();
    assert_eq!(keys, vec![permission.to_owned()]);
    tx.rollback().await.unwrap();

    // A revoke followed by a re-grant leaves the exact same key visible,
    // but must not restore the old lease's generation.
    for (granted, idempotency_key) in [(false, "runtime-revoke"), (true, "runtime-regrant")] {
        service
            .assign(command(
                tenant,
                role,
                ArtifactPermissionAssignmentScope::Tenant,
                installation,
                permission,
                actor,
                granted,
                idempotency_key,
            ))
            .await
            .unwrap();
    }
    let tx = db.begin().await.unwrap();
    let (keys, current_generation) =
        SeaOrmArtifactPermissionAuthorizer::authorized_keys_with_generation_on(
            &tx,
            tenant,
            actor,
            installation,
            ArtifactPermissionAssignmentScope::Tenant,
            "sample",
            digest,
        )
        .await
        .unwrap();
    assert_eq!(keys, vec![permission.to_owned()]);
    assert_eq!(current_generation, admitted_generation + 2);
    for (scope, slug, release, allowed) in [
        (
            ArtifactPermissionAssignmentScope::Tenant,
            "sample",
            digest,
            true,
        ),
        (
            ArtifactPermissionAssignmentScope::Platform,
            "sample",
            digest,
            false,
        ),
        (
            ArtifactPermissionAssignmentScope::Tenant,
            "different",
            digest,
            false,
        ),
        (
            ArtifactPermissionAssignmentScope::Tenant,
            "sample",
            "different",
            false,
        ),
    ] {
        let keys = SeaOrmArtifactPermissionAuthorizer::authorized_keys_on(
            &tx,
            tenant,
            actor,
            installation,
            scope,
            slug,
            release,
        )
        .await
        .unwrap();
        assert_eq!(
            keys,
            if allowed {
                vec![permission.to_owned()]
            } else {
                Vec::new()
            }
        );
    }
    for statement in [
        "UPDATE users SET status = 'banned'",
        "UPDATE users SET status = 'active'; UPDATE tenants SET is_active = FALSE",
    ] {
        tx.execute_unprepared(statement).await.unwrap();
        assert!(
            SeaOrmArtifactPermissionAuthorizer::authorized_keys_on(
                &tx,
                tenant,
                actor,
                installation,
                ArtifactPermissionAssignmentScope::Tenant,
                "sample",
                digest,
            )
            .await
            .unwrap()
            .is_empty()
        );
    }
    tx.execute_unprepared("UPDATE tenants SET is_active = TRUE")
        .await
        .unwrap();
    tx.execute_unprepared("DELETE FROM user_roles")
        .await
        .unwrap();
    assert!(
        SeaOrmArtifactPermissionAuthorizer::authorized_keys_on(
            &tx,
            tenant,
            actor,
            installation,
            ArtifactPermissionAssignmentScope::Tenant,
            "sample",
            digest,
        )
        .await
        .unwrap()
        .is_empty()
    );
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn direct_artifact_grant_sql_advances_generation_and_rollback_does_not() {
    use sea_orm::TransactionTrait;
    let db = setup_database().await;
    let tenant = Uuid::new_v4();
    let role = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let installation = Uuid::new_v4();
    let key = "sample.events.handle";
    insert_role_and_actor(&db, tenant, role, actor).await;
    let permission = insert_definition(&db, "platform", installation, key).await;
    let grant = Uuid::new_v4();
    let sql = format!(
        "INSERT INTO rbac_artifact_role_permissions (id, tenant_id, role_id, artifact_permission_id, permission_scope_key, granted_by_actor_id)
         VALUES ('{grant}', '{tenant}', '{role}', '{permission}', 'platform', '{actor}')"
    );
    db.execute_unprepared(&sql).await.unwrap();
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        2
    );
    db.execute_unprepared("UPDATE rbac_artifact_role_permissions SET role_id = role_id")
        .await
        .unwrap();
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        2
    );
    let tx = db.begin().await.unwrap();
    tx.execute_unprepared("DELETE FROM rbac_artifact_role_permissions")
        .await
        .unwrap();
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&tx)
            .await
            .unwrap(),
        3
    );
    tx.rollback().await.unwrap();
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        2
    );
    db.execute_unprepared("DELETE FROM rbac_artifact_role_permissions")
        .await
        .unwrap();
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        3
    );
    db.execute_unprepared(&sql).await.unwrap();
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        4
    );
    db.execute_unprepared("UPDATE rbac_invalidation_state SET generation = 9223372036854775807")
        .await
        .unwrap();
    assert!(
        db.execute_unprepared("DELETE FROM rbac_artifact_role_permissions")
            .await
            .is_err()
    );
    assert_eq!(table_count(&db, "rbac_artifact_role_permissions").await, 1);
}

#[tokio::test]
async fn retired_receipt_never_reapplies_old_grant() {
    let db = setup_database().await;
    let tenant = Uuid::new_v4();
    let role = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let installation = Uuid::new_v4();
    let key = "sample.events.handle";
    insert_role_and_actor(&db, tenant, role, actor).await;
    insert_definition(&db, &format!("tenant:{tenant}"), installation, key).await;
    let service = RbacArtifactPermissionAssignmentService::new(
        db.clone(),
        Arc::new(SqliteArtifactPermissionEventPublisher { fail: false }),
    );
    let grant = command(
        tenant,
        role,
        ArtifactPermissionAssignmentScope::Tenant,
        installation,
        key,
        actor,
        true,
        "old-grant",
    );
    assert!(service.assign(grant.clone()).await.unwrap().applied);
    assert!(!service.assign(grant.clone()).await.unwrap().applied);
    let mut revoke = grant.clone();
    revoke.granted = false;
    revoke.idempotency_key = "revoke".into();
    assert!(service.assign(revoke).await.unwrap().applied);
    db.execute_unprepared(
        "DELETE FROM rbac_artifact_role_permission_operations WHERE idempotency_key = 'old-grant'",
    )
    .await
    .unwrap();
    assert_eq!(
        service.assign(grant).await,
        Err(ArtifactPermissionAssignmentError::OperationRetired)
    );
    assert_eq!(table_count(&db, "rbac_artifact_role_permissions").await, 0);
    assert_eq!(table_count(&db, "rbac_artifact_permission_events").await, 2);
    assert_eq!(
        table_count(&db, "rbac_artifact_operation_witnesses").await,
        2
    );
}
