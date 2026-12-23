use async_graphql::{EmptySubscription, Schema};
use rustok_api::{AuthContext, AuthPrincipalContext, AuthPrincipalKind, Permission, TenantContext};
use rustok_rbac::graphql::{
    RbacGraphqlRoleWriteError, RbacLockedMutationAuthority, RbacModuleAvailabilityError,
    RbacModuleAvailabilityHandle, RbacModuleAvailabilityProvider, RbacMutation,
    RbacMutationAuthority, RbacMutationAuthorityHandle, RbacQuery,
};

/// The owner SQL fixtures intentionally omit Auth's session/user schema.
/// Supply an explicit test-only authority adapter, never a production fallback.
struct TestMutationAuthority {
    permissions: Vec<Permission>,
    availability: Option<rustok_rbac::PermissionAvailability>,
    deny_commit: bool,
    rename_before_lock: Option<DatabaseConnection>,
}
#[async_trait::async_trait]
impl RbacMutationAuthority for TestMutationAuthority {
    async fn prepare(&self) -> Result<(), RbacGraphqlRoleWriteError> {
        if let Some(db) = &self.rename_before_lock {
            db.execute_unprepared("UPDATE roles SET slug = 'renamed_editor' WHERE slug = 'editor'")
                .await
                .map_err(|error| RbacGraphqlRoleWriteError::Internal(error.to_string()))?;
        }
        Ok(())
    }
    async fn lock(
        &self,
        _tx: &sea_orm::DatabaseTransaction,
        _tenant_id: Uuid,
        _actor_id: Uuid,
        _target_role_id: Option<Uuid>,
        _required: &[Permission],
    ) -> Result<RbacLockedMutationAuthority, RbacGraphqlRoleWriteError> {
        Ok(RbacLockedMutationAuthority {
            permissions: self.permissions.clone(),
            availability: self.availability.clone(),
            deadline: chrono::Utc::now() + chrono::Duration::minutes(1),
        })
    }
    async fn lock_role_grant_replacement_fence_on(
        &self,
        _tx: &sea_orm::DatabaseTransaction,
        _tenant_id: Uuid,
    ) -> Result<(), RbacGraphqlRoleWriteError> {
        // This RBAC-only fixture has no Auth admissions.
        Ok(())
    }

    async fn revoke_role_delegation_on(
        &self,
        _tx: &sea_orm::DatabaseTransaction,
        _tenant_id: Uuid,
        _role_id: Uuid,
    ) -> Result<(), sea_orm::DbErr> {
        // This RBAC-only fixture has no Auth tables or delegated credentials.
        Ok(())
    }

    async fn ensure_deadline(
        &self,
        _tx: &sea_orm::DatabaseTransaction,
        _authority: &RbacLockedMutationAuthority,
    ) -> Result<(), RbacGraphqlRoleWriteError> {
        if self.deny_commit {
            Err(RbacGraphqlRoleWriteError::Forbidden(
                "credential expired".into(),
            ))
        } else {
            Ok(())
        }
    }
}
fn test_authority(
    permissions: Vec<Permission>,
    availability: Option<rustok_rbac::PermissionAvailability>,
    deny_commit: bool,
) -> RbacMutationAuthorityHandle {
    RbacMutationAuthorityHandle(std::sync::Arc::new(TestMutationAuthority {
        permissions,
        availability,
        deny_commit,
        rename_before_lock: None,
    }))
}
use sea_orm::{ConnectionTrait, Database, DatabaseConnection};
use uuid::Uuid;

async fn install_static_grant_tracking(db: &DatabaseConnection) {
    use rustok_core::MigrationSource;
    use sea_orm::TransactionTrait;
    use sea_orm_migration::SchemaManager;

    for name in [
        "m20261127_000003_create_rbac_role_grant_revision",
        "m20261127_000207_couple_static_relation_generation",
    ] {
        let migration = rustok_rbac::RbacModule
            .migrations()
            .into_iter()
            .find(|migration| migration.name() == name)
            .expect("canonical RBAC grant migration");
        let tx = db.begin().await.unwrap();
        migration.up(&SchemaManager::new(&tx)).await.unwrap();
        tx.commit().await.unwrap();
    }
}

async fn setup_test_db() -> DatabaseConnection {
    let db = Database::connect("sqlite::memory:")
        .await
        .expect("connect sqlite memory");

    db.execute_unprepared(
        r#"
        CREATE TABLE tenants (
            id TEXT PRIMARY KEY NOT NULL,
            name TEXT NOT NULL,
            slug TEXT UNIQUE NOT NULL
        );
        CREATE TABLE users (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL
        );
        CREATE TABLE roles (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            name TEXT NOT NULL,
            slug TEXT NOT NULL,
            description TEXT,
            is_system BOOLEAN NOT NULL DEFAULT 0,
            created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
            UNIQUE(tenant_id, slug),
            UNIQUE(tenant_id, id)
        );
        CREATE TABLE permissions (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            resource TEXT NOT NULL,
            action TEXT NOT NULL,
            description TEXT,
            created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
            UNIQUE(tenant_id, resource, action)
        );
        CREATE TABLE role_permissions (
            id TEXT PRIMARY KEY NOT NULL,
            role_id TEXT NOT NULL,
            permission_id TEXT NOT NULL,
            UNIQUE(role_id, permission_id)
        );
        CREATE TABLE user_roles (
            id TEXT PRIMARY KEY NOT NULL,
            user_id TEXT NOT NULL,
            role_id TEXT NOT NULL,
            UNIQUE(user_id, role_id)
        );
        CREATE TABLE rbac_invalidation_state (
            scope TEXT PRIMARY KEY NOT NULL,
            generation BIGINT NOT NULL,
            updated_at TEXT NOT NULL
        );
        INSERT INTO rbac_invalidation_state (scope, generation, updated_at)
        VALUES ('permissions', 0, CURRENT_TIMESTAMP);
        CREATE TABLE rbac_artifact_role_permissions (
            id TEXT PRIMARY KEY,
            tenant_id TEXT NOT NULL,
            role_id TEXT NOT NULL,
            artifact_permission_id TEXT NOT NULL,
            permission_scope_key TEXT NOT NULL,
            granted_by_actor_id TEXT NOT NULL,
            granted_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (tenant_id, role_id) REFERENCES roles (tenant_id, id) ON DELETE RESTRICT,
            UNIQUE (tenant_id, role_id, artifact_permission_id)
        );
        CREATE TABLE rbac_native_role_permissions (
            tenant_id TEXT NOT NULL,
            role_id TEXT NOT NULL,
            permission_key TEXT NOT NULL,
            PRIMARY KEY (tenant_id, role_id, permission_key),
            FOREIGN KEY (tenant_id, role_id) REFERENCES roles (tenant_id, id) ON DELETE RESTRICT
        );
        CREATE TABLE rbac_artifact_role_permission_operations (
            id TEXT PRIMARY KEY,
            tenant_id TEXT NOT NULL,
            idempotency_key TEXT NOT NULL,
            role_id TEXT NOT NULL,
            artifact_permission_id TEXT NOT NULL,
            permission_scope_key TEXT NOT NULL,
            actor_id TEXT NOT NULL,
            granted BOOLEAN NOT NULL,
            applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (tenant_id, role_id) REFERENCES roles (tenant_id, id) ON DELETE RESTRICT,
            UNIQUE (tenant_id, idempotency_key)
        );
        CREATE TABLE rbac_localized_presentations (
            tenant_id TEXT NOT NULL,
            resource_kind TEXT NOT NULL,
            resource_key TEXT NOT NULL,
            locale TEXT NOT NULL,
            name TEXT NOT NULL,
            description TEXT,
            copy_revision INTEGER NOT NULL DEFAULT 1,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            PRIMARY KEY (tenant_id, resource_kind, resource_key, locale)
        );
        "#,
    )
    .await
    .expect("create test tables");

    install_static_grant_tracking(&db).await;
    install_role_lifecycle_guards(&db).await;
    db
}

async fn install_role_lifecycle_guards(db: &DatabaseConnection) {
    use rustok_core::MigrationSource;
    use sea_orm::TransactionTrait;
    use sea_orm_migration::SchemaManager;

    let migration = rustok_rbac::RbacModule
        .migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20261201_000243_guard_static_parent_identity")
        .expect("static parent identity migration");
    let tx = db.begin().await.unwrap();
    migration.up(&SchemaManager::new(&tx)).await.unwrap();
    tx.commit().await.unwrap();
}

fn test_schema(
    db: DatabaseConnection,
    tenant_id: Uuid,
    user_id: Uuid,
    permissions: Vec<Permission>,
) -> Schema<RbacQuery, RbacMutation, EmptySubscription> {
    let auth = AuthContext {
        user_id,
        session_id: Uuid::new_v4(),
        tenant_id,
        permissions,
        client_id: None,
        scopes: Vec::new(),
        grant_type: "direct".to_string(),
    };
    let principal = AuthPrincipalContext::new(AuthPrincipalKind::DirectUser);
    let tenant = TenantContext {
        id: tenant_id,
        name: "Test Tenant".to_string(),
        slug: "test-tenant".to_string(),
        domain: None,
        settings: serde_json::json!({}),
        default_locale: "en".to_string(),
        is_active: true,
    };

    Schema::build(RbacQuery, RbacMutation, EmptySubscription)
        .data(db)
        .data(test_authority(auth.permissions.clone(), None, false))
        .data(auth)
        .data(principal)
        .data(tenant)
        .finish()
}

#[tokio::test]
async fn rbac_navigation_hint_matches_read_admission_without_role_names() {
    let db = setup_test_db().await;
    for (permissions, expected) in [
        (vec![Permission::USERS_READ], true),
        (vec![Permission::SETTINGS_MANAGE], true),
        (vec![Permission::USERS_MANAGE], true),
        (vec![Permission::POSTS_MANAGE], false),
        (vec![], false),
    ] {
        let schema = test_schema(db.clone(), Uuid::new_v4(), Uuid::new_v4(), permissions);
        let response = schema.execute("{ rbacReadAllowed }").await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        assert_eq!(
            response.data.into_json().unwrap()["rbacReadAllowed"],
            expected
        );
        let roles = schema.execute("{ roles { slug } }").await;
        assert_eq!(roles.errors.is_empty(), expected);
    }
    let schema = Schema::build(RbacQuery, RbacMutation, EmptySubscription).finish();
    let response = schema.execute("{ rbacReadAllowed }").await;
    assert!(response.errors.is_empty());
    assert_eq!(response.data.into_json().unwrap()["rbacReadAllowed"], false);
}

#[tokio::test]
async fn rbac_write_capabilities_distinguish_definitions_from_membership() {
    let db = setup_test_db().await;
    for (permission, manage_definitions, assign_users) in [
        (Permission::USERS_READ, false, false),
        (Permission::SETTINGS_MANAGE, true, false),
        (Permission::USERS_MANAGE, true, true),
        (Permission::POSTS_MANAGE, false, false),
    ] {
        let schema = test_schema(db.clone(), Uuid::new_v4(), Uuid::new_v4(), vec![permission]);
        let response = schema
            .execute("{ rbacWriteCapabilities { manageRoleDefinitions assignUserRoles } }")
            .await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        assert_eq!(
            response.data.into_json().unwrap()["rbacWriteCapabilities"],
            serde_json::json!({
                "manageRoleDefinitions": manage_definitions,
                "assignUserRoles": assign_users,
            })
        );
    }
    let schema = Schema::build(RbacQuery, RbacMutation, EmptySubscription).finish();
    let response = schema
        .execute("{ rbacWriteCapabilities { manageRoleDefinitions assignUserRoles } }")
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    assert_eq!(
        response.data.into_json().unwrap()["rbacWriteCapabilities"],
        serde_json::json!({ "manageRoleDefinitions": false, "assignUserRoles": false })
    );
}

#[tokio::test]
async fn rbac_navigation_hint_denies_delegated_service_and_cross_tenant_principals() {
    let tenant_id = Uuid::new_v4();
    for (kind, routed_tenant_id) in [
        (AuthPrincipalKind::DelegatedUser, tenant_id),
        (AuthPrincipalKind::Service, tenant_id),
        (AuthPrincipalKind::DirectUser, Uuid::new_v4()),
    ] {
        let auth = AuthContext {
            user_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            tenant_id,
            permissions: vec![Permission::USERS_MANAGE],
            client_id: None,
            scopes: Vec::new(),
            grant_type: "direct".to_string(),
        };
        let tenant = TenantContext {
            id: routed_tenant_id,
            name: "Test Tenant".to_string(),
            slug: "test-tenant".to_string(),
            domain: None,
            settings: serde_json::json!({}),
            default_locale: "en".to_string(),
            is_active: true,
        };
        let schema = Schema::build(RbacQuery, RbacMutation, EmptySubscription)
            .data(auth)
            .data(AuthPrincipalContext::new(kind))
            .data(tenant)
            .finish();
        let response = schema
            .execute("{ rbacReadAllowed rbacWriteCapabilities { manageRoleDefinitions assignUserRoles } }")
            .await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        let data = response.data.into_json().unwrap();
        assert_eq!(data["rbacReadAllowed"], false);
        assert_eq!(
            data["rbacWriteCapabilities"],
            serde_json::json!({ "manageRoleDefinitions": false, "assignUserRoles": false })
        );
        assert!(!schema.execute("{ roles { slug } }").await.errors.is_empty());
    }
}

#[tokio::test]
async fn test_platform_permissions_query_returns_catalog() {
    let db = setup_test_db().await;
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();

    let schema = test_schema(
        db,
        tenant_id,
        user_id,
        vec![Permission::SETTINGS_READ, Permission::SETTINGS_MANAGE],
    );

    let query = r#"
        query {
            platformPermissions {
                id
                resource
                action
            }
        }
    "#;

    let res = schema.execute(query).await;
    assert!(res.errors.is_empty(), "Errors: {:?}", res.errors);

    let data = res.data.into_json().expect("json data");
    let permissions = data["platformPermissions"]
        .as_array()
        .expect("platformPermissions array");

    assert!(
        permissions.len() > 50,
        "Platform permissions should contain dozens of resources and actions"
    );

    // Empty tenant: the GraphQL projection must match the published
    // vocabulary exactly, without requiring bootstrap writes.
    let expected: std::collections::BTreeSet<_> = Permission::CATALOG
        .iter()
        .map(ToString::to_string)
        .collect();
    let actual: std::collections::BTreeSet<_> = permissions
        .iter()
        .map(|item| {
            let id = item["id"].as_str().unwrap();
            let permission: Permission = id.parse().unwrap();
            assert_eq!(item["resource"], permission.resource.to_string());
            assert_eq!(item["action"], permission.action.to_string());
            id.to_string()
        })
        .collect();
    assert_eq!(actual, expected);
    assert_eq!(permissions.len(), expected.len());

    // Verify key platform resources are represented.
    let ids: Vec<&str> = permissions
        .iter()
        .filter_map(|p| p["id"].as_str())
        .collect();
    assert!(ids.contains(&"users:create"));
    assert!(ids.contains(&"users:manage"));
    assert!(ids.contains(&"settings:manage"));
    assert!(ids.contains(&"analytics:export"));
}

#[tokio::test]
async fn test_custom_role_lifecycle_and_system_role_invariants() {
    let db = setup_test_db().await;
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();

    // 1. Create a system role and a custom role
    let schema = test_schema(
        db.clone(),
        tenant_id,
        user_id,
        vec![
            Permission::SETTINGS_READ,
            Permission::SETTINGS_MANAGE,
            // The actor may only grant permissions it effectively holds
            // (authority ceiling), so the fixture carries the grants the
            // lifecycle below assigns to the custom role.
            Permission::POSTS_CREATE,
            Permission::POSTS_READ,
            Permission::POSTS_UPDATE,
            Permission::POSTS_DELETE,
            Permission::PAGES_READ,
        ],
    );

    // Seed system role super_admin
    db.execute_raw(sea_orm::Statement::from_sql_and_values(
        sea_orm::DbBackend::Sqlite,
        "INSERT INTO roles (id, tenant_id, name, slug, description, is_system) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        vec![
            Uuid::new_v4().into(),
            tenant_id.into(),
            "Super Admin".into(),
            "super_admin".into(),
            "Built-in".into(),
            true.into(),
        ],
    ))
    .await
    .expect("insert system role");

    // Try to delete the super administrator role -> MUST FAIL
    let del_system_mutation_role = listed_role(&schema, "super_admin").await;
    let res = schema
        .execute(role_deletion_request(&del_system_mutation_role))
        .await;
    assert!(!res.errors.is_empty(), "Deleting super_admin must fail");
    assert!(
        res.errors[0]
            .message
            .contains("Cannot delete the super administrator role"),
        "Actual error: {}",
        res.errors[0].message
    );

    // A seeded default role other than super_admin is an ordinary tenant
    // record: it can be deleted while unassigned.
    db.execute_raw(sea_orm::Statement::from_sql_and_values(
        sea_orm::DbBackend::Sqlite,
        "INSERT INTO roles (id, tenant_id, name, slug, description, is_system) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        vec![
            Uuid::new_v4().into(),
            tenant_id.into(),
            "Manager".into(),
            "manager".into(),
            "Built-in".into(),
            true.into(),
        ],
    ))
    .await
    .expect("insert default manager role");
    let del_default_mutation_role = listed_role(&schema, "manager").await;
    let res = schema
        .execute(role_deletion_request(&del_default_mutation_role))
        .await;
    assert!(
        res.errors.is_empty(),
        "Deleting an unassigned default role must succeed: {:?}",
        res.errors
    );

    // Try to restrict super_admin permissions -> MUST FAIL
    let update_superadmin_mutation = r#"
        mutation($roleId: UUID!, $snapshot: String!) {
            updateRole(input: { roleId: $roleId,
                slug: "super_admin",
                expectedGrantSnapshot: $snapshot, permissions: ["users:read"]
            }) {
                success
            }
        }
    "#;
    let res = schema
        .execute(
            role_grant_update_request(&schema, "super_admin", update_superadmin_mutation).await,
        )
        .await;
    assert!(
        !res.errors.is_empty(),
        "Modifying super_admin permissions must fail"
    );
    assert!(
        res.errors[0]
            .message
            .contains("Super administrator permissions are immutable"),
        "Actual error: {}",
        res.errors[0].message
    );

    // 2. Create custom role -> MUST SUCCEED
    let create_custom_mutation = r#"
        mutation {
            createRole(input: {
                name: "Content Editor",
                slug: "content_editor",
                description: "Can manage posts and pages",
                permissions: ["posts:create", "posts:read", "pages:read"]
            }) {
                success
                role {
                    id
                    slug
                    displayName
                    description
                    isSystem
                    permissions
                }
            }
        }
    "#;
    let res = schema.execute(create_custom_mutation).await;
    assert!(res.errors.is_empty(), "Errors: {:?}", res.errors);
    let data = res.data.into_json().expect("json data");
    let role = &data["createRole"]["role"];
    assert_eq!(role["slug"], "content_editor");
    assert_eq!(role["displayName"], "Content Editor");
    assert_eq!(role["isSystem"], false);
    let perms = role["permissions"].as_array().expect("permissions array");
    assert_eq!(perms.len(), 3);

    // 3. Update custom role -> MUST SUCCEED
    let update_custom_mutation = r#"
        mutation($roleId: UUID!, $snapshot: String!, $metadata: String!) {
            updateRole(input: { expectedMetadataSnapshot: $metadata, roleId: $roleId,
                slug: "content_editor",
                name: "Senior Content Editor",
                expectedGrantSnapshot: $snapshot, permissions: ["posts:create", "posts:read", "posts:update", "posts:delete"]
            }) {
                success
                role {
                    displayName
                    permissions
                }
            }
        }
    "#;
    let res = schema
        .execute(role_grant_update_request(&schema, "content_editor", update_custom_mutation).await)
        .await;
    assert!(res.errors.is_empty(), "Errors: {:?}", res.errors);
    let data = res.data.into_json().expect("json data");
    assert_eq!(
        data["updateRole"]["role"]["displayName"],
        "Senior Content Editor"
    );
    assert_eq!(
        data["updateRole"]["role"]["permissions"]
            .as_array()
            .unwrap()
            .len(),
        4
    );

    // 4. Assign custom role to a user and try to delete -> MUST FAIL
    let target_user = Uuid::new_v4();
    let custom_role_id: Uuid = role["id"]
        .as_str()
        .expect("role id")
        .parse()
        .expect("parse uuid");
    db.execute_raw(sea_orm::Statement::from_sql_and_values(
        sea_orm::DbBackend::Sqlite,
        "INSERT INTO user_roles (id, user_id, role_id) VALUES (?1, ?2, ?3)",
        vec![
            Uuid::new_v4().into(),
            target_user.into(),
            custom_role_id.into(),
        ],
    ))
    .await
    .expect("assign role");

    let del_assigned_mutation_role = listed_role(&schema, "content_editor").await;
    let res = schema
        .execute(role_deletion_request(&del_assigned_mutation_role))
        .await;
    assert!(!res.errors.is_empty(), "Deleting assigned role must fail");
    assert!(
        res.errors[0]
            .message
            .contains("currently assigned to 1 user(s)"),
        "Actual error: {}",
        res.errors[0].message
    );

    // 5. Unassign user and delete custom role -> MUST SUCCEED
    db.execute_raw(sea_orm::Statement::from_sql_and_values(
        sea_orm::DbBackend::Sqlite,
        "DELETE FROM user_roles WHERE role_id = ?1",
        vec![custom_role_id.into()],
    ))
    .await
    .expect("unassign role");

    let res = schema
        .execute(role_deletion_request(&del_assigned_mutation_role))
        .await;
    assert!(
        res.errors.is_empty(),
        "Deleting unassigned custom role must succeed: {:?}",
        res.errors
    );
    let data = res.data.into_json().expect("json data");
    assert_eq!(data["deleteRole"]["success"], true);
    assert_eq!(data["deleteRole"]["slug"], "content_editor");
    assert_eq!(
        data["deleteRole"]["roleId"],
        del_assigned_mutation_role["id"]
    );
}

#[tokio::test]
async fn test_role_mutation_conflict_and_not_found_semantics() {
    let db = setup_test_db().await;
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    let schema = test_schema(
        db.clone(),
        tenant_id,
        user_id,
        vec![Permission::SETTINGS_MANAGE, Permission::POSTS_READ],
    );

    let create_mutation = r#"
        mutation {
            createRole(input: {
                name: "Editor",
                slug: "editor",
                permissions: ["posts:read"]
            }) { success }
        }
    "#;
    let res = schema.execute(create_mutation).await;
    assert!(res.errors.is_empty(), "Errors: {:?}", res.errors);

    // Re-creating the same slug is a clean client-facing conflict, never a
    // raw database constraint error.
    let res = schema.execute(create_mutation).await;
    assert!(!res.errors.is_empty(), "Duplicate slug must fail");
    let message = &res.errors[0].message;
    assert!(
        message.contains("already exists"),
        "Actual error: {message}"
    );
    assert!(
        !message.to_lowercase().contains("unique")
            && !message.to_lowercase().contains("constraint"),
        "Raw database error leaked to client: {message}"
    );

    // Deleting twice: the second delete reports not-found instead of a
    // phantom success.
    let delete_mutation_role = listed_role(&schema, "editor").await;
    let delete_mutation_id = delete_mutation_role["id"].as_str().unwrap();
    let res = schema
        .execute(role_deletion_request(&delete_mutation_role))
        .await;
    assert!(res.errors.is_empty(), "Errors: {:?}", res.errors);
    let res = schema
        .execute(role_deletion_request(&delete_mutation_role))
        .await;
    assert!(!res.errors.is_empty(), "Second delete must fail");
    assert!(
        res.errors[0].message.contains("not found"),
        "Actual error: {}",
        res.errors[0].message
    );

    // Updating a role that does not exist reports not-found.
    let update_mutation = r#"
        mutation($roleId: UUID!, $metadata: String!) {
            updateRole(input: { expectedMetadataSnapshot: $metadata, roleId: $roleId, slug: "editor", name: "Ghost" }) { success }
        }
    "#;
    let res = schema
        .execute(role_metadata_request_for_id(
            update_mutation,
            delete_mutation_id,
            delete_mutation_role["metadataSnapshot"].as_str().unwrap(),
        ))
        .await;
    assert!(!res.errors.is_empty(), "Updating a missing role must fail");
    assert!(
        res.errors[0].message.contains("not found"),
        "Actual error: {}",
        res.errors[0].message
    );
}

struct RecordingRoleWriter {
    assignments: std::sync::Arc<std::sync::Mutex<Vec<(Uuid, Uuid, String)>>>,
}

#[async_trait::async_trait]
impl rustok_rbac::graphql::RbacGraphqlRoleWriter for RecordingRoleWriter {
    async fn assign_user_role(
        &self,
        _tenant_id: &Uuid,
        _actor_id: &Uuid,
        user_id: &Uuid,
        role_id: Uuid,
        role_slug: &str,
    ) -> Result<(), rustok_rbac::graphql::RbacGraphqlRoleWriteError> {
        self.assignments.lock().expect("writer lock").push((
            *user_id,
            role_id,
            role_slug.to_string(),
        ));
        Ok(())
    }
}

#[tokio::test]
async fn test_assign_user_role_requires_and_forwards_role_identity() {
    let db = setup_test_db().await;
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    let target_user = Uuid::new_v4();
    let assignments = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let auth = AuthContext {
        user_id,
        session_id: Uuid::new_v4(),
        tenant_id,
        permissions: vec![Permission::USERS_MANAGE],
        client_id: None,
        scopes: Vec::new(),
        grant_type: "direct".to_string(),
    };
    let tenant = TenantContext {
        id: tenant_id,
        name: "Test Tenant".to_string(),
        slug: "test-tenant".to_string(),
        domain: None,
        settings: serde_json::json!({}),
        default_locale: "en".to_string(),
        is_active: true,
    };
    let schema = Schema::build(RbacQuery, RbacMutation, EmptySubscription)
        .data(db)
        .data(auth)
        .data(AuthPrincipalContext::new(AuthPrincipalKind::DirectUser))
        .data(tenant)
        .data(rustok_rbac::graphql::RbacGraphqlRoleWriterHandle(
            std::sync::Arc::new(RecordingRoleWriter {
                assignments: assignments.clone(),
            }),
        ))
        .finish();

    for slug in ["content_editor", "admin"] {
        let role_id = Uuid::new_v4();
        let response = schema.execute(format!(
            r#"mutation {{
                assignUserRole(input: {{userId: "{target_user}", roleId: "{role_id}", roleSlug: "{slug}"}}) {{
                    success userId roleId role
                }}
            }}"#,
        )).await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        let receipt = response.data.into_json().unwrap();
        assert_eq!(receipt["assignUserRole"]["roleId"], role_id.to_string());
        assert_eq!(receipt["assignUserRole"]["role"], slug);
        assert_eq!(
            assignments.lock().unwrap().last(),
            Some(&(target_user, role_id, slug.to_string())),
        );
    }

    for fields in [
        r#"roleSlug: "content_editor""#,
        r#"roleSlug: "content_editor", roleId: "00000000-0000-0000-0000-000000000000""#,
        r#"roleSlug: "!", roleId: "11111111-1111-4111-8111-111111111111""#,
    ] {
        let response = schema.execute(format!(
            r#"mutation {{ assignUserRole(input: {{userId: "{target_user}", {fields}}}) {{ success }} }}"#,
        )).await;
        assert_eq!(response.errors.len(), 1);
    }
    assert_eq!(assignments.lock().unwrap().len(), 2);
}

struct UnavailableTenantPolicy {
    expected_tenant_id: Uuid,
}

#[async_trait::async_trait]
impl RbacModuleAvailabilityProvider for UnavailableTenantPolicy {
    async fn permission_availability(
        &self,
        tenant_id: &Uuid,
    ) -> Result<rustok_rbac::PermissionAvailability, RbacModuleAvailabilityError> {
        assert_eq!(*tenant_id, self.expected_tenant_id);
        Err(RbacModuleAvailabilityError)
    }
}

#[tokio::test]
async fn role_and_permission_queries_do_not_present_policy_failure_as_module_state() {
    let tenant_id = Uuid::new_v4();
    let schema = test_schema(
        setup_test_db().await,
        tenant_id,
        Uuid::new_v4(),
        vec![Permission::SETTINGS_READ],
    );
    let provider = RbacModuleAvailabilityHandle(std::sync::Arc::new(UnavailableTenantPolicy {
        expected_tenant_id: tenant_id,
    }));

    for query in [
        "{ roles { slug } }",
        "{ platformPermissions { moduleStatus } }",
    ] {
        let response = schema
            .execute(async_graphql::Request::new(query).data(provider.clone()))
            .await;
        assert_eq!(response.errors.len(), 1);
        assert_eq!(
            response.errors[0].message,
            RbacModuleAvailabilityError.to_string()
        );
        assert_eq!(response.data, async_graphql::Value::Null);
        // An explicitly uncomposed schema still supports its core catalog.
        assert!(schema.execute(query).await.errors.is_empty());
    }
}

struct DisabledBlogAvailability;

#[async_trait::async_trait]
impl rustok_rbac::graphql::RbacModuleAvailabilityProvider for DisabledBlogAvailability {
    async fn permission_availability(
        &self,
        _tenant_id: &Uuid,
    ) -> Result<rustok_rbac::PermissionAvailability, RbacModuleAvailabilityError> {
        Ok(rustok_rbac::PermissionAvailability::new(
            std::collections::BTreeMap::from([
                ("posts:read".to_string(), "blog".to_string()),
                ("posts:create".to_string(), "blog".to_string()),
            ]),
            std::collections::BTreeSet::new(),
        ))
    }
}

#[tokio::test]
async fn test_disabled_module_permissions_are_annotated_and_not_grantable() {
    let db = setup_test_db().await;
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    let auth = AuthContext {
        user_id,
        session_id: Uuid::new_v4(),
        tenant_id,
        permissions: vec![
            Permission::SETTINGS_READ,
            Permission::SETTINGS_MANAGE,
            Permission::POSTS_READ,
        ],
        client_id: None,
        scopes: Vec::new(),
        grant_type: "direct".to_string(),
    };
    let tenant = TenantContext {
        id: tenant_id,
        name: "Test Tenant".to_string(),
        slug: "test-tenant".to_string(),
        domain: None,
        settings: serde_json::json!({}),
        default_locale: "en".to_string(),
        is_active: true,
    };
    let locked_availability =
        rustok_rbac::graphql::RbacModuleAvailabilityProvider::permission_availability(
            &DisabledBlogAvailability,
            &tenant_id,
        )
        .await
        .expect("fixture availability");
    let schema = Schema::build(RbacQuery, RbacMutation, EmptySubscription)
        .data(db)
        .data(test_authority(
            auth.permissions.clone(),
            Some(locked_availability),
            false,
        ))
        .data(auth)
        .data(AuthPrincipalContext::new(AuthPrincipalKind::DirectUser))
        .data(tenant)
        .data(rustok_rbac::graphql::RbacModuleAvailabilityHandle(
            std::sync::Arc::new(DisabledBlogAvailability),
        ))
        .finish();

    // The catalog annotates module ownership and tenant availability.
    let res = schema
        .execute("query { platformPermissions { id moduleSlug moduleStatus } }")
        .await;
    assert!(res.errors.is_empty(), "Errors: {:?}", res.errors);
    let data = res.data.into_json().expect("json data");
    let items = data["platformPermissions"].as_array().expect("items");
    let posts_read = items
        .iter()
        .find(|item| item["id"] == "posts:read")
        .expect("posts:read in catalog");
    assert_eq!(posts_read["moduleSlug"], "blog");
    assert_eq!(posts_read["moduleStatus"], "disabled");
    let users_read = items
        .iter()
        .find(|item| item["id"] == "users:read")
        .expect("users:read in catalog");
    assert_eq!(users_read["moduleStatus"], "core");

    // Granting a dormant permission is refused with a clear client error.
    let res = schema
        .execute(
            r#"mutation { createRole(input: { name: "Blog Editor", slug: "blog_editor", permissions: ["posts:read"] }) { success } }"#,
        )
        .await;
    assert!(!res.errors.is_empty(), "Dormant grant must fail");
    assert!(
        res.errors[0].message.contains("disabled"),
        "Actual error: {}",
        res.errors[0].message
    );
}

struct RecordingGrantNotifier {
    db: DatabaseConnection,
    observations: std::sync::Arc<std::sync::Mutex<Vec<(u64, u64)>>>,
    fail: bool,
}

#[async_trait::async_trait]
impl rustok_rbac::graphql::RbacGraphqlRoleWriter for RecordingGrantNotifier {
    async fn role_permissions_committed(
        &self,
        _: &Uuid,
        _: &Uuid,
        generation: u64,
    ) -> Result<(), rustok_rbac::graphql::RbacGraphqlRoleWriteError> {
        let persisted = rustok_rbac::read_permission_invalidation_generation(&self.db)
            .await
            .map_err(|error| {
                rustok_rbac::graphql::RbacGraphqlRoleWriteError::Internal(error.to_string())
            })?;
        self.observations
            .lock()
            .unwrap()
            .push((generation, persisted));
        if self.fail {
            Err(rustok_rbac::graphql::RbacGraphqlRoleWriteError::Internal(
                "simulated failure".to_string(),
            ))
        } else {
            Ok(())
        }
    }
}

async fn create_editor(schema: &Schema<RbacQuery, RbacMutation, EmptySubscription>) {
    let response = schema.execute(r#"
        mutation { createRole(input: {name: "Editor", slug: "editor", permissions: ["posts:read"]}) { success } }
    "#).await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
}

/// Read the role identity and snapshot through the same owner projection as clients.
async fn listed_role(
    schema: &Schema<RbacQuery, RbacMutation, EmptySubscription>,
    slug: &str,
) -> serde_json::Value {
    let result = schema
        .execute("{ roles { slug id grantSnapshot metadataSnapshot } }")
        .await;
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    let response = result.data.into_json().expect("role directory data");
    response["roles"]
        .as_array()
        .expect("role directory")
        .iter()
        .find(|role| role["slug"] == slug)
        .expect("listed role")
        .clone()
}

async fn role_grant_update_request(
    schema: &Schema<RbacQuery, RbacMutation, EmptySubscription>,
    slug: &str,
    document: &str,
) -> async_graphql::Request {
    let role = listed_role(schema, slug).await;
    let snapshot = role["grantSnapshot"].as_str().expect("grant snapshot");
    async_graphql::Request::new(document).variables(async_graphql::Variables::from_json(
        serde_json::json!({ "snapshot": snapshot, "roleId": role["id"], "metadata": role["metadataSnapshot"] }),
    ))
}

fn role_metadata_request_for_id(
    document: &str,
    role_id: &str,
    metadata: &str,
) -> async_graphql::Request {
    async_graphql::Request::new(document).variables(async_graphql::Variables::from_json(
        serde_json::json!({ "roleId": role_id, "metadata": metadata }),
    ))
}

async fn role_metadata_request(
    schema: &Schema<RbacQuery, RbacMutation, EmptySubscription>,
    slug: &str,
    document: &str,
) -> async_graphql::Request {
    let role = listed_role(schema, slug).await;
    role_metadata_request_for_id(
        document,
        role["id"].as_str().expect("role UUID"),
        role["metadataSnapshot"]
            .as_str()
            .expect("metadata snapshot"),
    )
}

fn role_deletion_request(role: &serde_json::Value) -> async_graphql::Request {
    role_deletion_request_for_id(role, role["id"].as_str().expect("role UUID"))
}

fn role_deletion_request_for_id(role: &serde_json::Value, role_id: &str) -> async_graphql::Request {
    async_graphql::Request::new(
        r#"
        mutation DeleteRole($slug: String!, $roleId: UUID!, $grants: String!, $metadata: String!) {
            deleteRole(slug: $slug, roleId: $roleId,
                expectedGrantSnapshot: $grants, expectedMetadataSnapshot: $metadata) {
                success slug roleId
            }
        }
    "#,
    )
    .variables(async_graphql::Variables::from_json(serde_json::json!({
        "slug": role["slug"], "roleId": role_id,
        "grants": role["grantSnapshot"], "metadata": role["metadataSnapshot"],
    })))
}

async fn editor_state(db: &DatabaseConnection) -> (String, Vec<String>) {
    let row = db
        .query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DbBackend::Sqlite,
            "SELECT name FROM roles WHERE slug = 'editor'".to_string(),
        ))
        .await
        .unwrap()
        .unwrap();
    let name: String = row.try_get("", "name").unwrap();
    let rows = db.query_all_raw(sea_orm::Statement::from_string(
        sea_orm::DbBackend::Sqlite,
        "SELECT p.resource, p.action FROM roles r JOIN role_permissions rp ON rp.role_id = r.id JOIN permissions p ON p.id = rp.permission_id WHERE r.slug = 'editor' ORDER BY p.resource, p.action".to_string(),
    )).await.unwrap();
    let grants = rows
        .into_iter()
        .map(|row| {
            format!(
                "{}:{}",
                row.try_get::<String>("", "resource").unwrap(),
                row.try_get::<String>("", "action").unwrap()
            )
        })
        .collect();
    (name, grants)
}

#[tokio::test]
async fn role_grant_edit_commits_generation_and_notifies_after_commit() {
    use rustok_rbac::graphql::RbacGraphqlRoleWriterHandle;
    let db = setup_test_db().await;
    let schema = test_schema(
        db.clone(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        vec![Permission::SETTINGS_MANAGE, Permission::POSTS_MANAGE],
    );
    create_editor(&schema).await;
    let observations = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let writer = RbacGraphqlRoleWriterHandle(std::sync::Arc::new(RecordingGrantNotifier {
        db: db.clone(),
        observations: observations.clone(),
        fail: false,
    }));

    let metadata = schema
        .execute(
            role_metadata_request(&schema, "editor", "mutation($roleId: UUID!, $metadata: String!) { updateRole(input: { expectedMetadataSnapshot: $metadata, roleId: $roleId, slug: \"editor\", name: \"Senior\"}) { success } }").await
            .data(writer.clone()),
        )
        .await;
    assert!(metadata.errors.is_empty(), "{:?}", metadata.errors);
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        2
    );
    assert!(observations.lock().unwrap().is_empty());

    let update = "mutation($roleId: UUID!, $snapshot: String!, $metadata: String!) { updateRole(input: { expectedMetadataSnapshot: $metadata, roleId: $roleId, slug: \"editor\", name: \"Changed\", expectedGrantSnapshot: $snapshot, permissions: [\"posts:update\"]}) { success } }";
    let response = schema
        .execute(
            role_grant_update_request(&schema, "editor", update)
                .await
                .data(writer.clone()),
        )
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    assert_eq!(
        editor_state(&db).await,
        ("Changed".to_string(), vec!["posts:update".to_string()])
    );
    // One cutover increment, one initial grant, then one delete and insert.
    assert_eq!(*observations.lock().unwrap(), vec![(4, 4)]);
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        4
    );

    // Reapplying the same grants from the latest snapshot must not touch
    // the relation, even when the input contains
    // duplicate canonical keys. Rejecting DML makes a hidden rewrite fail.
    db.execute_unprepared(
        "CREATE TRIGGER reject_replay_insert BEFORE INSERT ON role_permissions BEGIN SELECT RAISE(ABORT, 'unexpected replay insert'); END;
         CREATE TRIGGER reject_replay_delete BEFORE DELETE ON role_permissions BEGIN SELECT RAISE(ABORT, 'unexpected replay delete'); END"
    ).await.unwrap();
    let repeated = schema
        .execute(
            role_grant_update_request(&schema, "editor", update)
                .await
                .data(writer.clone()),
        )
        .await;
    assert!(repeated.errors.is_empty(), "{:?}", repeated.errors);
    let duplicate = schema.execute(role_grant_update_request(&schema, "editor", r#"mutation($roleId: UUID!, $snapshot: String!) { updateRole(input: { roleId: $roleId, slug: "editor", expectedGrantSnapshot: $snapshot, permissions: ["posts:update", "posts:update"]}) { success } }"#).await.data(writer.clone())).await;
    assert!(duplicate.errors.is_empty(), "{:?}", duplicate.errors);
    assert_eq!(*observations.lock().unwrap(), vec![(4, 4)]);
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        4
    );
    db.execute_unprepared("DROP TRIGGER reject_replay_insert; DROP TRIGGER reject_replay_delete")
        .await
        .unwrap();

    let clear = "mutation($roleId: UUID!, $snapshot: String!) { updateRole(input: { roleId: $roleId, slug: \"editor\", expectedGrantSnapshot: $snapshot, permissions: []}) { success } }";
    for _ in 0..2 {
        let response = schema
            .execute(
                role_grant_update_request(&schema, "editor", clear)
                    .await
                    .data(writer.clone()),
            )
            .await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        assert!(editor_state(&db).await.1.is_empty());
        assert_eq!(*observations.lock().unwrap(), vec![(4, 4), (5, 5)]);
        assert_eq!(
            rustok_rbac::read_permission_invalidation_generation(&db)
                .await
                .unwrap(),
            5
        );
    }
}

#[tokio::test]
async fn role_grant_edit_rolls_back_if_generation_is_missing_or_exhausted() {
    for exhausted in [false, true] {
        let db = setup_test_db().await;
        let schema = test_schema(
            db.clone(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            vec![Permission::SETTINGS_MANAGE, Permission::POSTS_MANAGE],
        );
        create_editor(&schema).await;
        let observations = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let writer = rustok_rbac::graphql::RbacGraphqlRoleWriterHandle(std::sync::Arc::new(
            RecordingGrantNotifier {
                db: db.clone(),
                observations: observations.clone(),
                fail: false,
            },
        ));
        if exhausted {
            db.execute_unprepared("UPDATE rbac_invalidation_state SET generation = 9223372036854775807 WHERE scope = 'permissions'").await.unwrap();
        } else {
            db.execute_unprepared(
                "DELETE FROM rbac_invalidation_state WHERE scope = 'permissions'",
            )
            .await
            .unwrap();
        }
        let response = schema.execute(role_grant_update_request(&schema, "editor", "mutation($roleId: UUID!, $snapshot: String!, $metadata: String!) { updateRole(input: { expectedMetadataSnapshot: $metadata, roleId: $roleId, slug: \"editor\", name: \"Must Roll Back\", expectedGrantSnapshot: $snapshot, permissions: [\"posts:update\"]}) { success } }").await.data(writer)).await;
        assert!(!response.errors.is_empty());
        assert!(observations.lock().unwrap().is_empty());
        assert!(
            !response.errors[0]
                .message
                .contains("rbac_invalidation_state")
        );
        assert_eq!(
            editor_state(&db).await,
            ("Editor".to_string(), vec!["posts:read".to_string()])
        );
        if exhausted {
            assert_eq!(
                rustok_rbac::read_permission_invalidation_generation(&db)
                    .await
                    .unwrap(),
                i64::MAX as u64
            );
        } else {
            assert!(
                rustok_rbac::read_permission_invalidation_generation(&db)
                    .await
                    .is_err()
            );
        }
    }
}

#[tokio::test]
async fn role_grant_write_failure_rolls_back_without_advancing_generation() {
    let db = setup_test_db().await;
    let schema = test_schema(
        db.clone(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        vec![Permission::SETTINGS_MANAGE, Permission::POSTS_MANAGE],
    );
    create_editor(&schema).await;
    db.execute_unprepared(
        "CREATE TRIGGER reject_role_grant BEFORE INSERT ON role_permissions BEGIN SELECT RAISE(ABORT, 'simulated grant write failure'); END",
    ).await.unwrap();
    let response = schema.execute(role_grant_update_request(&schema, "editor", "mutation($roleId: UUID!, $snapshot: String!, $metadata: String!) { updateRole(input: { expectedMetadataSnapshot: $metadata, roleId: $roleId, slug: \"editor\", name: \"Must Roll Back\", expectedGrantSnapshot: $snapshot, permissions: [\"posts:update\"]}) { success } }").await).await;
    assert!(!response.errors.is_empty());
    assert!(
        !response.errors[0]
            .message
            .contains("simulated grant write failure")
    );
    assert_eq!(
        editor_state(&db).await,
        ("Editor".to_string(), vec!["posts:read".to_string()])
    );
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        2
    );
}

#[tokio::test]
async fn suppressed_role_grant_insert_or_delete_rolls_back() {
    for event in ["INSERT", "DELETE"] {
        let db = setup_test_db().await;
        let schema = test_schema(
            db.clone(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            vec![Permission::SETTINGS_MANAGE, Permission::POSTS_MANAGE],
        );
        create_editor(&schema).await;
        db.execute_unprepared(&format!(
            "CREATE TRIGGER suppress_role_grant BEFORE {event} ON role_permissions BEGIN SELECT RAISE(IGNORE); END",
        )).await.unwrap();
        let response = schema.execute(role_grant_update_request(&schema, "editor", "mutation($roleId: UUID!, $snapshot: String!, $metadata: String!) { updateRole(input: { expectedMetadataSnapshot: $metadata, roleId: $roleId, slug: \"editor\", name: \"Must Roll Back\", expectedGrantSnapshot: $snapshot, permissions: [\"posts:update\"]}) { success } }").await).await;
        assert!(!response.errors.is_empty(), "{event}");
        assert_eq!(
            editor_state(&db).await,
            ("Editor".to_string(), vec!["posts:read".to_string()])
        );
        assert_eq!(
            rustok_rbac::read_permission_invalidation_generation(&db)
                .await
                .unwrap(),
            2
        );
    }
}

#[tokio::test]
async fn role_create_rejects_suppressed_or_rewritten_definition() {
    for trigger in [
        "CREATE TRIGGER broken_role BEFORE INSERT ON roles BEGIN SELECT RAISE(IGNORE); END",
        "CREATE TRIGGER broken_role AFTER INSERT ON roles BEGIN UPDATE roles SET name = 'Rewritten' WHERE id = NEW.id; END",
    ] {
        let db = setup_test_db().await;
        let schema = test_schema(
            db.clone(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            vec![Permission::SETTINGS_MANAGE],
        );
        db.execute_unprepared(trigger).await.unwrap();
        let response = schema.execute(
            r#"mutation { createRole(input: {name: "Empty Role", slug: "empty_role", permissions: []}) { success } }"#,
        ).await;
        assert!(!response.errors.is_empty(), "{trigger}");
        let roles = schema.execute("{ roles { slug } }").await;
        assert!(roles.errors.is_empty(), "{:?}", roles.errors);
        assert!(
            roles.data.into_json().unwrap()["roles"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            rustok_rbac::read_permission_invalidation_generation(&db)
                .await
                .unwrap(),
            0
        );
    }
}

#[tokio::test]
async fn role_grant_readback_rejects_successful_insert_with_missing_effect() {
    for create in [true, false] {
        let db = setup_test_db().await;
        let schema = test_schema(
            db.clone(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            vec![Permission::SETTINGS_MANAGE, Permission::POSTS_MANAGE],
        );
        if !create {
            create_editor(&schema).await;
        }
        let generation = rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap();
        db.execute_unprepared(
            "CREATE TRIGGER erase_grant AFTER INSERT ON role_permissions BEGIN DELETE FROM role_permissions WHERE id = NEW.id; END",
        ).await.unwrap();
        let request = if create {
            async_graphql::Request::new(
                r#"mutation { createRole(input: {name: "Editor", slug: "editor", permissions: ["posts:read"]}) { success } }"#,
            )
        } else {
            role_grant_update_request(
                &schema, "editor",
                r#"mutation($roleId: UUID!, $snapshot: String!, $metadata: String!) { updateRole(input: { expectedMetadataSnapshot: $metadata, roleId: $roleId, slug: "editor", name: "Must Roll Back", expectedGrantSnapshot: $snapshot, permissions: ["posts:update"]}) { success } }"#,
            ).await
        };
        let response = schema.execute(request).await;
        assert!(!response.errors.is_empty(), "create={create}");
        if create {
            let roles = schema.execute("{ roles { slug } }").await;
            assert!(roles.errors.is_empty(), "{:?}", roles.errors);
            assert!(
                roles.data.into_json().unwrap()["roles"]
                    .as_array()
                    .unwrap()
                    .is_empty()
            );
        } else {
            assert_eq!(
                editor_state(&db).await,
                ("Editor".to_string(), vec!["posts:read".to_string()])
            );
        }
        assert_eq!(
            rustok_rbac::read_permission_invalidation_generation(&db)
                .await
                .unwrap(),
            generation
        );
    }
}

#[tokio::test]
async fn role_update_rejects_rewritten_definition() {
    let db = setup_test_db().await;
    let schema = test_schema(
        db.clone(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        vec![Permission::SETTINGS_MANAGE, Permission::POSTS_MANAGE],
    );
    create_editor(&schema).await;
    db.execute_unprepared(
        "CREATE TRIGGER rewrite_name AFTER UPDATE OF name ON roles WHEN NEW.name = 'Requested' BEGIN UPDATE roles SET name = 'Rewritten' WHERE id = NEW.id; END",
    ).await.unwrap();
    let response = schema.execute(role_grant_update_request(&schema, "editor", r#"mutation($roleId: UUID!, $snapshot: String!, $metadata: String!) { updateRole(input: { expectedMetadataSnapshot: $metadata, roleId: $roleId, slug: "editor", name: "Requested", expectedGrantSnapshot: $snapshot, permissions: ["posts:update"]}) { success } }"#).await).await;
    assert!(!response.errors.is_empty());
    assert_eq!(
        editor_state(&db).await,
        ("Editor".to_string(), vec!["posts:read".to_string()])
    );
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        2
    );
}

#[tokio::test]
async fn role_grant_edit_callback_failure_does_not_undo_commit() {
    use rustok_rbac::graphql::RbacGraphqlRoleWriterHandle;
    let db = setup_test_db().await;
    let schema = test_schema(
        db.clone(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        vec![Permission::SETTINGS_MANAGE, Permission::POSTS_MANAGE],
    );
    create_editor(&schema).await;
    let observations = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let writer = RbacGraphqlRoleWriterHandle(std::sync::Arc::new(RecordingGrantNotifier {
        db: db.clone(),
        observations: observations.clone(),
        fail: true,
    }));
    let response = schema.execute(role_grant_update_request(&schema, "editor", "mutation($roleId: UUID!, $snapshot: String!) { updateRole(input: { roleId: $roleId, slug: \"editor\", expectedGrantSnapshot: $snapshot, permissions: [\"posts:update\"]}) { success } }").await.data(writer)).await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    assert_eq!(
        response.data.into_json().unwrap()["updateRole"]["success"],
        true
    );
    assert_eq!(*observations.lock().unwrap(), vec![(4, 4), (4, 4)]);
    assert_eq!(editor_state(&db).await.1, vec!["posts:update".to_string()]);
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        4
    );
}

struct LegacyInvalidationNotifier(std::sync::Arc<std::sync::atomic::AtomicUsize>);

#[async_trait::async_trait]
impl rustok_rbac::graphql::RbacGraphqlRoleWriter for LegacyInvalidationNotifier {
    async fn invalidate_role_users(
        &self,
        _: &Uuid,
        _: &Uuid,
    ) -> Result<(), rustok_rbac::graphql::RbacGraphqlRoleWriteError> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
}

#[tokio::test]
async fn generation_callback_defaults_to_legacy_membership_hook() {
    use rustok_rbac::graphql::RbacGraphqlRoleWriter;
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let writer = LegacyInvalidationNotifier(calls.clone());
    writer
        .role_permissions_committed(&Uuid::new_v4(), &Uuid::new_v4(), 42)
        .await
        .unwrap();
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[tokio::test]
async fn update_role_preserves_dormant_grants_clears_description_and_syncs_system_display_name() {
    use sea_orm::Statement;
    use std::collections::{BTreeMap, BTreeSet};

    struct BlogDisabledAvailability;
    #[async_trait::async_trait]
    impl RbacModuleAvailabilityProvider for BlogDisabledAvailability {
        async fn permission_availability(
            &self,
            _tenant_id: &Uuid,
        ) -> Result<rustok_rbac::PermissionAvailability, RbacModuleAvailabilityError> {
            let mut ownership = BTreeMap::new();
            ownership.insert("blog_posts:create".to_string(), "blog".to_string());
            ownership.insert("blog_categories:create".to_string(), "blog".to_string());
            Ok(rustok_rbac::PermissionAvailability::new(
                ownership,
                BTreeSet::new(),
            ))
        }
    }

    let db = setup_test_db().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        sea_orm::DbBackend::Sqlite,
        "INSERT INTO tenants (id, name, slug) VALUES (?, ?, ?)",
        vec![tenant_id.into(), "Test Tenant".into(), "test-tenant".into()],
    ))
    .await
    .unwrap();
    let schema = test_schema(
        db.clone(),
        tenant_id,
        actor_id,
        vec![
            Permission::SETTINGS_READ,
            Permission::SETTINGS_MANAGE,
            Permission::PRODUCTS_READ,
        ],
    );

    // Explicit fixture creation: listing roles must never bootstrap authority.
    db.execute_raw(Statement::from_sql_and_values(
        sea_orm::DbBackend::Sqlite,
        "INSERT INTO roles (id, tenant_id, name, slug, is_system) VALUES (?, ?, 'Manager', 'manager', 1)",
        vec![Uuid::new_v4().into(), tenant_id.into()],
    ))
    .await
    .unwrap();

    let role_id = Uuid::new_v4();
    let dormant_perm_candidate = Uuid::new_v4();

    db.execute_raw(Statement::from_sql_and_values(
        sea_orm::DbBackend::Sqlite,
        "INSERT INTO roles (id, tenant_id, name, slug, description, is_system) VALUES (?, ?, ?, ?, ?, 0)",
        vec![
            role_id.into(),
            tenant_id.into(),
            "Content Editor".into(),
            "content_editor".into(),
            "Initial description".into(),
        ],
    ))
    .await
    .unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        sea_orm::DbBackend::Sqlite,
        "INSERT INTO permissions (id, tenant_id, resource, action) VALUES (?, ?, 'blog_posts', ' create ') ON CONFLICT (tenant_id, resource, action) DO NOTHING",
        vec![dormant_perm_candidate.into(), tenant_id.into()],
    ))
    .await
    .unwrap();
    let dormant_perm_id: Uuid = db
        .query_one_raw(Statement::from_sql_and_values(
            sea_orm::DbBackend::Sqlite,
            "SELECT id FROM permissions WHERE tenant_id = ? AND resource = 'blog_posts' AND action = ' create '",
            vec![tenant_id.into()],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "id")
        .unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        sea_orm::DbBackend::Sqlite,
        "INSERT INTO role_permissions (id, role_id, permission_id) VALUES (?, ?, ?)",
        vec![
            Uuid::new_v4().into(),
            role_id.into(),
            dormant_perm_id.into(),
        ],
    ))
    .await
    .unwrap();

    // Actor permissions intentionally OMIT blog_posts:create because disabled-module
    // permissions are stripped at authentication time.
    let availability = RbacModuleAvailabilityHandle(std::sync::Arc::new(BlogDisabledAvailability));
    let locked_availability = BlogDisabledAvailability
        .permission_availability(&tenant_id)
        .await
        .expect("fixture availability");
    let locked_authority = test_authority(
        vec![
            Permission::SETTINGS_READ,
            Permission::SETTINGS_MANAGE,
            Permission::PRODUCTS_READ,
        ],
        Some(locked_availability),
        false,
    );

    // Administrative views must agree with the typed runtime before a
    // grant replacement normalizes the persisted spelling.
    let before = schema
        .execute(
            async_graphql::Request::new(
                "{ roles { slug permissions inactivePermissions } platformPermissions { id moduleStatus } }",
            )
            .data(availability.clone()),
        )
        .await;
    assert!(before.errors.is_empty(), "{:?}", before.errors);
    let before = before.data.into_json().unwrap();
    let role = before["roles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|role| role["slug"] == "content_editor")
        .unwrap();
    assert_eq!(
        role["permissions"],
        serde_json::json!(["blog_posts:create"])
    );
    assert_eq!(
        role["inactivePermissions"],
        serde_json::json!(["blog_posts:create"])
    );
    let catalog = before["platformPermissions"].as_array().unwrap();
    assert_eq!(
        catalog
            .iter()
            .filter(|item| item["id"] == "blog_posts:create")
            .count(),
        1
    );
    assert!(
        !catalog
            .iter()
            .any(|item| item["id"] == "blog_posts: create ")
    );
    assert_eq!(
        catalog
            .iter()
            .find(|item| item["id"] == "blog_posts:create")
            .unwrap()["moduleStatus"],
        "disabled"
    );
    assert!(catalog.iter().any(|item| item["id"] == "messages:manage"));

    let metadata = schema
        .execute(
            role_metadata_request(&schema, "content_editor", r#"mutation($roleId: UUID!, $metadata: String!) { updateRole(input: { expectedMetadataSnapshot: $metadata, roleId: $roleId, slug: "content_editor", name: "Content Editor" }) { role { permissions inactivePermissions } } }"#).await
            .data(availability.clone())
            .data(locked_authority.clone()),
        )
        .await;
    assert!(metadata.errors.is_empty(), "{:?}", metadata.errors);
    let metadata = metadata.data.into_json().unwrap();
    assert_eq!(
        metadata["updateRole"]["role"]["permissions"],
        serde_json::json!(["blog_posts:create"])
    );
    assert_eq!(
        metadata["updateRole"]["role"]["inactivePermissions"],
        serde_json::json!(["blog_posts:create"])
    );

    // 1. Saving with existing dormant grant + active grant succeeds, AND description can be cleared with null.
    let res = schema
        .execute(
            role_grant_update_request(&schema, "content_editor", r#"mutation($roleId: UUID!, $snapshot: String!, $metadata: String!) {
                    updateRole(input: { expectedMetadataSnapshot: $metadata, roleId: $roleId,
                        slug: "content_editor",
                        name: "Editorial Lead",
                        description: null,
                        expectedGrantSnapshot: $snapshot, permissions: ["blog_posts:create", "products:read"]
                    }) {
                        success
                        role { displayName description permissions inactivePermissions }
                    }
                }"#).await
            .data(availability.clone())
            .data(locked_authority.clone()),
        )
        .await;
    assert!(
        res.errors.is_empty(),
        "expected dormant grant retention to succeed: {:?}",
        res.errors
    );
    let data = res.data.into_json().unwrap();
    assert_eq!(data["updateRole"]["role"]["displayName"], "Editorial Lead");
    assert!(data["updateRole"]["role"]["description"].is_null());
    assert_eq!(
        data["updateRole"]["role"]["inactivePermissions"],
        serde_json::json!(["blog_posts:create"])
    );

    // 2. Omitting description keeps current description (set first via non-empty string).
    let set_desc = schema
        .execute(role_metadata_request(&schema, "content_editor", r#"mutation($roleId: UUID!, $metadata: String!) { updateRole(input: { expectedMetadataSnapshot: $metadata, roleId: $roleId, slug: "content_editor", description: "Restored desc" }) { role { description } } }"#).await)
        .await;
    assert!(set_desc.errors.is_empty(), "{:?}", set_desc.errors);
    let keep_desc = schema
        .execute(role_metadata_request(&schema, "content_editor", r#"mutation($roleId: UUID!, $metadata: String!) { updateRole(input: { expectedMetadataSnapshot: $metadata, roleId: $roleId, slug: "content_editor", name: "Editorial Lead V2" }) { role { displayName description } } }"#).await)
        .await;
    assert!(keep_desc.errors.is_empty(), "{:?}", keep_desc.errors);
    let keep_json = keep_desc.data.into_json().unwrap();
    assert_eq!(
        keep_json["updateRole"]["role"]["displayName"],
        "Editorial Lead V2"
    );
    assert_eq!(
        keep_json["updateRole"]["role"]["description"],
        "Restored desc"
    );

    // 3. Clearing via empty string clears back to null.
    let clear_empty = schema
        .execute(role_metadata_request(&schema, "content_editor", r#"mutation($roleId: UUID!, $metadata: String!) { updateRole(input: { expectedMetadataSnapshot: $metadata, roleId: $roleId, slug: "content_editor", description: "   " }) { role { description } } }"#).await)
        .await;
    assert!(clear_empty.errors.is_empty(), "{:?}", clear_empty.errors);
    assert!(clear_empty.data.into_json().unwrap()["updateRole"]["role"]["description"].is_null());

    // 4. Adding a *new* dormant permission or an active permission not held by actor still fails.
    let new_dormant = schema
        .execute(
            role_grant_update_request(&schema, "content_editor", r#"mutation($roleId: UUID!, $snapshot: String!) { updateRole(input: { roleId: $roleId, slug: "content_editor", expectedGrantSnapshot: $snapshot, permissions: ["blog_posts:create", "blog_categories:create"] }) { success } }"#).await
            .data(availability.clone()).data(locked_authority.clone()),
        )
        .await;
    assert!(
        !new_dormant.errors.is_empty(),
        "new dormant permission must be rejected"
    );

    let unheld_active = schema
        .execute(
            role_grant_update_request(&schema, "content_editor", r#"mutation($roleId: UUID!, $snapshot: String!) { updateRole(input: { roleId: $roleId, slug: "content_editor", expectedGrantSnapshot: $snapshot, permissions: ["blog_posts:create", "orders:manage"] }) { success } }"#).await
            .data(availability).data(locked_authority),
        )
        .await;
    assert!(
        !unheld_active.errors.is_empty(),
        "unheld active permission must be rejected"
    );

    // 5. Updating a system role's display name is reflected by `roles` query.
    let rename_system = schema
        .execute(role_metadata_request(&schema, "manager", r#"mutation($roleId: UUID!, $metadata: String!) { updateRole(input: { expectedMetadataSnapshot: $metadata, roleId: $roleId, slug: "manager", name: "Operations Lead" }) { role { slug displayName } } }"#).await)
        .await;
    assert!(
        rename_system.errors.is_empty(),
        "{:?}",
        rename_system.errors
    );
    let list_after = schema
        .execute(async_graphql::Request::new(
            "{ roles { slug displayName } }",
        ))
        .await;
    assert!(list_after.errors.is_empty(), "{:?}", list_after.errors);
    let roles_json = list_after.data.into_json().unwrap();
    let manager = roles_json["roles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["slug"] == "manager")
        .unwrap();
    assert_eq!(manager["displayName"], "Operations Lead");
}

#[tokio::test]
async fn undeclared_manage_of_disabled_resource_is_not_grantable() {
    use std::collections::{BTreeMap, BTreeSet};

    struct DisabledMessenger;
    #[async_trait::async_trait]
    impl RbacModuleAvailabilityProvider for DisabledMessenger {
        async fn permission_availability(
            &self,
            _: &Uuid,
        ) -> Result<rustok_rbac::PermissionAvailability, RbacModuleAvailabilityError> {
            Ok(messenger_disabled())
        }
    }
    fn messenger_disabled() -> rustok_rbac::PermissionAvailability {
        rustok_rbac::PermissionAvailability::new(
            BTreeMap::from([("messages:read".to_owned(), "messenger".to_owned())]),
            BTreeSet::new(),
        )
    }

    let db = setup_test_db().await;
    let permissions = vec![Permission::SETTINGS_MANAGE, Permission::MESSAGES_MANAGE];
    let schema = test_schema(
        db.clone(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        permissions.clone(),
    );
    let provider = RbacModuleAvailabilityHandle(std::sync::Arc::new(DisabledMessenger));
    let catalog = schema
        .execute(
            async_graphql::Request::new("{ platformPermissions { id moduleSlug moduleStatus } }")
                .data(provider),
        )
        .await;
    assert!(catalog.errors.is_empty(), "{:?}", catalog.errors);
    let json = catalog.data.into_json().unwrap();
    let item = json["platformPermissions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == "messages:manage")
        .unwrap();
    assert_eq!(item["moduleSlug"], "messenger");
    assert_eq!(item["moduleStatus"], "disabled");
    let response = schema.execute(async_graphql::Request::new(
        r#"mutation { createRole(input: {slug: "chat", name: "Chat", permissions: ["messages:manage"]}) { success } }"#,
    ).data(test_authority(permissions, Some(messenger_disabled()), false))).await;
    assert!(!response.errors.is_empty());
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        0
    );
    let roles = schema.execute("{ roles { slug } }").await;
    assert!(roles.errors.is_empty(), "{:?}", roles.errors);
    assert!(
        roles.data.into_json().unwrap()["roles"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn system_role_copy_patch_preserves_null_and_rejects_bad_revision_effects() {
    use sea_orm::{DbBackend, Statement};
    let db = setup_test_db().await;
    let tenant_id = Uuid::new_v4();
    let schema = test_schema(
        db.clone(),
        tenant_id,
        Uuid::new_v4(),
        vec![Permission::SETTINGS_MANAGE],
    );
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO roles (id, tenant_id, name, slug, description, is_system) VALUES (?, ?, 'Manager', 'manager', 'Base description', 1)",
        vec![Uuid::new_v4().into(), tenant_id.into()],
    )).await.unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO rbac_localized_presentations (tenant_id, resource_kind, resource_key, locale, name, description, copy_revision) VALUES (?, 'role', 'manager', 'en', 'Manager', NULL, 7)",
        vec![tenant_id.into()],
    )).await.unwrap();

    let read = || {
        db.query_one_raw(Statement::from_string(
        DbBackend::Sqlite,
        "SELECT c.name, c.description, c.copy_revision, r.name AS role_name FROM rbac_localized_presentations c JOIN roles r ON r.tenant_id = c.tenant_id AND r.slug = c.resource_key",
    ))
    };
    let rename = r#"mutation($roleId: UUID!, $metadata: String!) { updateRole(input: { expectedMetadataSnapshot: $metadata, roleId: $roleId, slug: "manager", name: "Lead"}) { success } }"#;
    for _ in 0..2 {
        let response = schema
            .execute(role_metadata_request(&schema, "manager", rename).await)
            .await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        let row = read().await.unwrap().unwrap();
        assert_eq!(row.try_get::<String>("", "name").unwrap(), "Lead");
        assert_eq!(
            row.try_get::<Option<String>>("", "description").unwrap(),
            None
        );
        assert_eq!(row.try_get::<i64>("", "copy_revision").unwrap(), 8);
    }

    db.execute_unprepared(
        "CREATE TRIGGER suppress_copy BEFORE UPDATE ON rbac_localized_presentations BEGIN SELECT RAISE(IGNORE); END",
    ).await.unwrap();
    let changed = r#"mutation($roleId: UUID!, $metadata: String!) { updateRole(input: { expectedMetadataSnapshot: $metadata, roleId: $roleId, slug: "manager", name: "Rejected"}) { success } }"#;
    assert!(
        !schema
            .execute(role_metadata_request(&schema, "manager", changed).await)
            .await
            .errors
            .is_empty()
    );
    assert_eq!(
        read()
            .await
            .unwrap()
            .unwrap()
            .try_get::<String>("", "role_name")
            .unwrap(),
        "Lead"
    );
    db.execute_unprepared("DROP TRIGGER suppress_copy")
        .await
        .unwrap();
    db.execute_unprepared(
        "UPDATE rbac_localized_presentations SET copy_revision = 9223372036854775807",
    )
    .await
    .unwrap();
    assert!(
        schema
            .execute(role_metadata_request(&schema, "manager", rename).await)
            .await
            .errors
            .is_empty()
    );
    assert!(
        !schema
            .execute(role_metadata_request(&schema, "manager", changed).await)
            .await
            .errors
            .is_empty()
    );
    let row = read().await.unwrap().unwrap();
    assert_eq!(row.try_get::<String>("", "role_name").unwrap(), "Lead");
    assert_eq!(row.try_get::<i64>("", "copy_revision").unwrap(), i64::MAX);
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn stale_role_editor_cannot_replace_newer_locale_copy() {
    use rustok_api::{RequestContext, RuntimeLocale};
    use rustok_rbac::{
        RbacPresentationResourceKind, RbacPresentationStore, SeaOrmRbacPresentationStore,
    };
    use sea_orm::{DbBackend, Statement};

    let db = setup_test_db().await;
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    let role_id = Uuid::new_v4();
    let schema = test_schema(
        db.clone(),
        tenant_id,
        user_id,
        vec![Permission::SETTINGS_MANAGE, Permission::USERS_READ],
    );
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO roles (id, tenant_id, name, slug, is_system) VALUES (?, ?, 'Manager', 'manager', 1)",
        vec![role_id.into(), tenant_id.into()],
    )).await.unwrap();
    let store = SeaOrmRbacPresentationStore::new(db.clone());
    let kind = RbacPresentationResourceKind::Role;
    let english = RuntimeLocale::new("en").unwrap();
    let original_copy = store
        .create_source(
            tenant_id,
            kind,
            "manager",
            english.clone(),
            "Team Lead".to_string(),
            None,
        )
        .await
        .unwrap();
    store
        .create_source(
            tenant_id,
            kind,
            "manager",
            RuntimeLocale::new("pt-BR").unwrap(),
            "Gerente de equipe".to_string(),
            None,
        )
        .await
        .unwrap();

    let request = |document: String, locale: &str| {
        async_graphql::Request::new(document).data(RequestContext {
            tenant_id,
            user_id: Some(user_id),
            channel_id: None,
            channel_slug: None,
            channel_resolution_source: None,
            locale: locale.to_owned(),
            correlation_id: "rbac-localized-metadata".to_string(),
        })
    };
    let read = |locale: &str| {
        let request = request(
            "{ roles { displayName description metadataSnapshot grantSnapshot permissions } }"
                .to_string(),
            locale,
        );
        let schema = &schema;
        async move {
            let response = schema.execute(request).await;
            assert!(response.errors.is_empty(), "{:?}", response.errors);
            response.data.into_json().unwrap()["roles"][0].clone()
        }
    };
    let opened_english = read("en").await;
    let opened_spanish = read("es-MX").await;
    let opened_portuguese = read("pt-BR").await;

    store
        .compare_and_set_source(
            tenant_id,
            kind,
            "manager",
            &english,
            original_copy.copy_revision,
            "Operations Lead".to_string(),
            Some("New translation".to_string()),
        )
        .await
        .unwrap();
    let updated_spanish = read("es-MX").await;
    assert_ne!(
        opened_spanish["metadataSnapshot"],
        updated_spanish["metadataSnapshot"]
    );
    assert_eq!(
        opened_portuguese["metadataSnapshot"],
        read("pt-BR").await["metadataSnapshot"]
    );

    store
        .create_source(
            tenant_id,
            kind,
            "manager",
            RuntimeLocale::new("es-MX").unwrap(),
            "Responsable de operaciones".to_string(),
            None,
        )
        .await
        .unwrap();

    for (locale, snapshot) in [
        ("en", &opened_english),
        ("es-MX", &opened_spanish),
        ("pt-BR", &opened_english), // A valid snapshot in another locale is not this edit.
    ] {
        let metadata = snapshot["metadataSnapshot"].as_str().unwrap();
        let grants = snapshot["grantSnapshot"].as_str().unwrap();
        let update = format!(
            r#"mutation {{
            updateRole(input: {{slug: "manager", roleId: "{role_id}", name: "Old draft",
                expectedMetadataSnapshot: "{metadata}", permissions: ["users:read"],
                expectedGrantSnapshot: "{grants}"}}) {{ success }}
        }}"#
        );
        let response = schema.execute(request(update, locale)).await;
        assert_eq!(response.errors.len(), 1);
        assert!(response.errors[0].message.contains("Role metadata changed"));
    }
    let final_english = read("en").await;
    assert_eq!(final_english["displayName"], "Operations Lead");
    assert_eq!(
        final_english["grantSnapshot"],
        opened_english["grantSnapshot"]
    );
    assert_eq!(final_english["permissions"], serde_json::json!([]));
    assert_eq!(
        read("es-MX").await["displayName"],
        "Responsable de operaciones"
    );
}

#[tokio::test]
async fn role_update_receipts_share_the_directory_locale_and_preserve_unedited_copy() {
    use rustok_api::{RequestContext, StoredLocale};
    use sea_orm::{DbBackend, Statement};

    let db = setup_test_db().await;
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    let role_id = Uuid::new_v4();
    let schema = test_schema(
        db.clone(),
        tenant_id,
        user_id,
        vec![Permission::SETTINGS_MANAGE, Permission::USERS_READ],
    );
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO roles (id, tenant_id, name, slug, is_system) VALUES (?, ?, 'Manager', 'manager', 1)",
        vec![role_id.into(), tenant_id.into()],
    )).await.unwrap();
    for (locale, name) in [("en", "Team Lead"), ("pt-BR", "Gerente de equipe")] {
        let locale = StoredLocale::new(locale).unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO rbac_localized_presentations (tenant_id, resource_kind, resource_key, locale, name, copy_revision) VALUES (?, 'role', 'manager', ?, ?, 7)",
            vec![tenant_id.into(), locale.as_str().into(), name.into()],
        )).await.unwrap();
    }
    let request = |document: String, locale: &str| {
        async_graphql::Request::new(document)
            .data(rustok_core::i18n::Locale::En)
            .data(RequestContext {
                tenant_id,
                user_id: Some(user_id),
                channel_id: None,
                channel_slug: None,
                channel_resolution_source: None,
                locale: locale.to_owned(),
                correlation_id: "rbac-role-receipt".to_string(),
            })
    };
    let lookup = || "{ roles { displayName grantSnapshot metadataSnapshot } }".to_string();
    let listed = schema.execute(request(lookup(), "pt-BR")).await;
    assert!(listed.errors.is_empty(), "{:?}", listed.errors);
    let listed = listed.data.into_json().unwrap();
    let grant_snapshot = listed["roles"][0]["grantSnapshot"].as_str().unwrap();
    assert_eq!(listed["roles"][0]["displayName"], "Gerente de equipe");
    let grant_only = format!(
        r#"mutation {{
            updateRole(input: {{slug: "manager", roleId: "{role_id}", permissions: ["users:read"],
                expectedGrantSnapshot: "{grant_snapshot}"}}) {{ role {{ displayName grants: permissions }} }}
        }}"#
    );
    let response = schema.execute(request(grant_only, "pt-BR")).await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    let response = response.data.into_json().unwrap();
    assert_eq!(
        response["updateRole"]["role"]["displayName"],
        "Gerente de equipe"
    );
    assert_eq!(
        response["updateRole"]["role"]["grants"],
        serde_json::json!(["users:read"])
    );

    let fallback = schema.execute(request(lookup(), "es-MX")).await;
    assert!(fallback.errors.is_empty(), "{:?}", fallback.errors);
    let fallback = fallback.data.into_json().unwrap();
    assert_eq!(fallback["roles"][0]["displayName"], "Team Lead");
    let metadata_snapshot = fallback["roles"][0]["metadataSnapshot"].as_str().unwrap();
    let description_only = format!(
        r#"mutation {{
            updateRole(input: {{slug: "manager", roleId: "{role_id}", description: "Operaciones",
                expectedMetadataSnapshot: "{metadata_snapshot}"}}) {{ role {{ displayName description }} }}
        }}"#
    );
    let response = schema.execute(request(description_only, "es-MX")).await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    let response = response.data.into_json().unwrap();
    assert_eq!(response["updateRole"]["role"]["displayName"], "Team Lead");
    assert_eq!(response["updateRole"]["role"]["description"], "Operaciones");
    let listed_after = schema.execute(request(lookup(), "es-MX")).await;
    assert!(listed_after.errors.is_empty(), "{:?}", listed_after.errors);
    assert_eq!(
        listed_after.data.into_json().unwrap()["roles"][0]["displayName"],
        "Team Lead"
    );

    let copies = db.query_all_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "SELECT locale, name, copy_revision FROM rbac_localized_presentations WHERE tenant_id = ? AND resource_key = 'manager'",
        vec![tenant_id.into()],
    )).await.unwrap();
    assert_eq!(copies.len(), 3);
    for (locale, name, revision) in [
        ("en", "Team Lead", 7_i64),
        ("pt-BR", "Gerente de equipe", 7),
        ("es-MX", "Team Lead", 1),
    ] {
        let locale = StoredLocale::new(locale).unwrap();
        let copy = copies
            .iter()
            .find(|row| row.try_get::<String>("", "locale").unwrap() == locale.as_str())
            .unwrap();
        assert_eq!(copy.try_get::<String>("", "name").unwrap(), name);
        assert_eq!(copy.try_get::<i64>("", "copy_revision").unwrap(), revision);
    }
}

#[tokio::test]
async fn load_tenant_roles_overview_on_resolves_custom_roles_inactive_perms_and_locales() {
    let db = setup_test_db().await;
    let tenant_id = Uuid::new_v4();
    let admin_role_id = Uuid::new_v4();
    let custom_role_id = Uuid::new_v4();
    let blog_perm_id = Uuid::new_v4();
    let users_perm_id = Uuid::new_v4();

    for (sql, params) in [
        (
            "INSERT INTO tenants (id, name, slug) VALUES (?, 'Acme', 'acme')",
            vec![tenant_id.into()],
        ),
        (
            "INSERT INTO roles (id, tenant_id, name, slug, description, is_system) VALUES (?, ?, 'Admin', 'admin', 'System admin', 1), (?, ?, 'Blog Curator', 'blog_curator', 'Curates blog', 0)",
            vec![
                admin_role_id.into(),
                tenant_id.into(),
                custom_role_id.into(),
                tenant_id.into(),
            ],
        ),
        (
            "INSERT INTO permissions (id, tenant_id, resource, action) VALUES (?, ?, 'blog_posts', 'read'), (?, ?, 'users', 'read')",
            vec![
                blog_perm_id.into(),
                tenant_id.into(),
                users_perm_id.into(),
                tenant_id.into(),
            ],
        ),
        (
            "INSERT INTO role_permissions (id, role_id, permission_id) VALUES (?, ?, ?), (?, ?, ?), (?, ?, ?)",
            vec![
                Uuid::new_v4().into(),
                admin_role_id.into(),
                users_perm_id.into(),
                Uuid::new_v4().into(),
                custom_role_id.into(),
                blog_perm_id.into(),
                Uuid::new_v4().into(),
                custom_role_id.into(),
                users_perm_id.into(),
            ],
        ),
        (
            "INSERT INTO rbac_localized_presentations (tenant_id, resource_kind, resource_key, locale, name) VALUES (?, 'role', 'admin', 'ru', 'Администратор')",
            vec![tenant_id.into()],
        ),
    ] {
        db.execute_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DbBackend::Sqlite,
            sql,
            params,
        ))
        .await
        .unwrap();
    }

    let availability = rustok_rbac::PermissionAvailability::new(
        std::collections::BTreeMap::from([("blog_posts:read".to_string(), "blog".to_string())]),
        std::collections::BTreeSet::new(),
    );
    let overview =
        rustok_rbac::load_tenant_roles_overview_on(&db, tenant_id, Some(&availability), Some("ru"))
            .await
            .unwrap();

    assert_eq!(overview.len(), 2);
    let admin = overview.iter().find(|r| r.slug == "admin").unwrap();
    assert_eq!(admin.display_name, "Администратор");
    assert_eq!(admin.permissions, vec!["users:read"]);
    assert!(admin.inactive_permissions.is_empty());

    let custom = overview.iter().find(|r| r.slug == "blog_curator").unwrap();
    assert_eq!(custom.display_name, "Blog Curator");
    assert_eq!(custom.permissions, vec!["blog_posts:read", "users:read"]);
    assert_eq!(custom.inactive_permissions, vec!["blog_posts:read"]);
    assert!(!custom.is_system);
}

#[tokio::test]
async fn role_mutations_require_live_ceiling_and_rollback_on_credential_expiry() {
    let db = setup_test_db().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let permissions = vec![Permission::SETTINGS_MANAGE, Permission::POSTS_READ];
    let schema = test_schema(db.clone(), tenant_id, actor_id, permissions.clone());
    let create = "mutation { createRole(input: {name: \"Editor\", slug: \"editor\", permissions: [\"posts:read\"]}) { success } }";
    let denied = schema
        .execute(async_graphql::Request::new(create).data(test_authority(
            vec![Permission::SETTINGS_MANAGE],
            None,
            false,
        )))
        .await;
    assert!(!denied.errors.is_empty());
    let expired = schema
        .execute(async_graphql::Request::new(create).data(test_authority(
            permissions.clone(),
            None,
            true,
        )))
        .await;
    assert!(!expired.errors.is_empty());
    create_editor(&schema).await;
    let before = editor_state(&db).await;
    let expired_update = schema.execute(role_grant_update_request(&schema, "editor", "mutation($roleId: UUID!, $snapshot: String!, $metadata: String!) { updateRole(input: { expectedMetadataSnapshot: $metadata, roleId: $roleId, slug: \"editor\", name: \"Changed\", expectedGrantSnapshot: $snapshot, permissions: []}) { success } }").await.data(test_authority(permissions.clone(), None, true))).await;
    assert!(!expired_update.errors.is_empty());
    assert_eq!(editor_state(&db).await, before);
    let role = listed_role(&schema, "editor").await;
    let expired_delete = schema
        .execute(role_deletion_request(&role).data(test_authority(permissions, None, true)))
        .await;
    assert!(!expired_delete.errors.is_empty());
    assert_eq!(editor_state(&db).await, before);
}

#[tokio::test]
async fn role_mutations_deny_disjoint_admitted_and_live_management_grants() {
    let db = setup_test_db().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let schema = test_schema(
        db.clone(),
        tenant_id,
        actor_id,
        vec![Permission::SETTINGS_MANAGE, Permission::POSTS_READ],
    );
    create_editor(&schema).await;
    let before = editor_state(&db).await;
    let authority = test_authority(
        vec![Permission::USERS_MANAGE, Permission::POSTS_READ],
        None,
        false,
    );
    let role = listed_role(&schema, "editor").await;
    let requests = [
        async_graphql::Request::new(r#"mutation { createRole(input: {name: "New role", slug: "new_role", permissions: ["posts:read"]}) { success } }"#),
        role_grant_update_request(
            &schema, "editor",
            r#"mutation($roleId: UUID!, $snapshot: String!, $metadata: String!) { updateRole(input: { expectedMetadataSnapshot: $metadata, roleId: $roleId, slug: "editor", name: "Changed", expectedGrantSnapshot: $snapshot, permissions: ["posts:read"]}) { success } }"#,
        ).await,
        role_deletion_request(&role),
    ];
    for request in requests {
        let response = schema.execute(request.data(authority.clone())).await;
        assert!(!response.errors.is_empty(), "mutation must fail closed");
        assert_eq!(editor_state(&db).await, before);
    }
    // A matching management grant remains sufficient, so the failed
    // attempts did not strand a lock or reserve the new role slug.
    let allowed = schema
        .execute(r#"mutation { createRole(input: {name: "New role", slug: "new_role", permissions: ["posts:read"]}) { success } }"#)
        .await;
    assert!(allowed.errors.is_empty(), "{:?}", allowed.errors);
}

#[tokio::test]
async fn stale_role_slug_cannot_mutate_or_delete_renamed_role() {
    for grant_replacement in [true, false] {
        let db = setup_test_db().await;
        let tenant_id = Uuid::new_v4();
        let actor_id = Uuid::new_v4();
        let permissions = vec![Permission::SETTINGS_MANAGE, Permission::POSTS_READ];
        let schema = test_schema(db.clone(), tenant_id, actor_id, permissions.clone());
        create_editor(&schema).await;
        let before = editor_state(&db).await;
        let authority = RbacMutationAuthorityHandle(std::sync::Arc::new(TestMutationAuthority {
            permissions,
            availability: None,
            deny_commit: false,
            rename_before_lock: Some(db.clone()),
        }));
        let request = if grant_replacement {
            role_grant_update_request(
                &schema, "editor",
                r#"mutation($roleId: UUID!, $snapshot: String!, $metadata: String!) { updateRole(input: { expectedMetadataSnapshot: $metadata, roleId: $roleId, slug: "editor", name: "Changed", expectedGrantSnapshot: $snapshot, permissions: []}) { success } }"#,
            ).await
        } else {
            let role = listed_role(&schema, "editor").await;
            role_deletion_request(&role)
        };
        let response = schema.execute(request.data(authority)).await;
        assert!(
            response
                .errors
                .iter()
                .any(|error| error.message.contains("Role 'editor' not found")),
            "grant_replacement={grant_replacement}: {:?}",
            response.errors
        );
        let row = db
            .query_one_raw(sea_orm::Statement::from_string(
                sea_orm::DbBackend::Sqlite,
                "SELECT is_system FROM roles WHERE slug = 'renamed_editor'".to_string(),
            ))
            .await
            .unwrap()
            .expect("renamed role must survive");
        assert!(!row.try_get::<bool>("", "is_system").unwrap());
        db.execute_unprepared("UPDATE roles SET slug = 'editor' WHERE slug = 'renamed_editor'")
            .await
            .unwrap();
        assert_eq!(editor_state(&db).await, before);
    }
}

/// Test adapter deliberately denies the second admission. The real host
/// checks credentials; this owner fixture verifies that it is called again.
struct DenyRetryAuthority {
    attempts: std::sync::atomic::AtomicUsize,
    locks: std::sync::atomic::AtomicUsize,
}

#[async_trait::async_trait]
impl RbacMutationAuthority for DenyRetryAuthority {
    async fn prepare(&self) -> Result<(), RbacGraphqlRoleWriteError> {
        self.attempts
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    async fn lock(
        &self,
        _tx: &sea_orm::DatabaseTransaction,
        _tenant_id: Uuid,
        _actor_id: Uuid,
        _target_role_id: Option<Uuid>,
        _required: &[Permission],
    ) -> Result<RbacLockedMutationAuthority, RbacGraphqlRoleWriteError> {
        if self.locks.fetch_add(1, std::sync::atomic::Ordering::SeqCst) > 0 {
            return Err(RbacGraphqlRoleWriteError::Forbidden(
                "credential revoked".into(),
            ));
        }
        Ok(RbacLockedMutationAuthority {
            permissions: vec![Permission::SETTINGS_MANAGE, Permission::POSTS_MANAGE],
            availability: None,
            deadline: chrono::Utc::now() + chrono::Duration::minutes(1),
        })
    }

    async fn lock_role_grant_replacement_fence_on(
        &self,
        _tx: &sea_orm::DatabaseTransaction,
        _tenant_id: Uuid,
    ) -> Result<(), RbacGraphqlRoleWriteError> {
        // This RBAC-only fixture has no Auth admissions.
        Ok(())
    }

    async fn revoke_role_delegation_on(
        &self,
        _tx: &sea_orm::DatabaseTransaction,
        _tenant_id: Uuid,
        _role_id: Uuid,
    ) -> Result<(), sea_orm::DbErr> {
        // This RBAC-only fixture has no Auth tables or delegated credentials.
        Ok(())
    }

    async fn ensure_deadline(
        &self,
        _tx: &sea_orm::DatabaseTransaction,
        _authority: &RbacLockedMutationAuthority,
    ) -> Result<(), RbacGraphqlRoleWriteError> {
        panic!("a denied retry must not reach commit")
    }
}

#[tokio::test]
#[ignore = "requires RUSTOK_RBAC_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
async fn postgres_role_update_retries_authority_after_generation_conflict() {
    use sea_orm::{ConnectOptions, DbBackend, TransactionTrait};
    use std::sync::{Arc, Mutex, atomic::Ordering};

    let url = std::env::var("RUSTOK_RBAC_TEST_DATABASE_URL").unwrap();
    let admin = Database::connect(&url).await.unwrap();
    assert_eq!(admin.get_database_backend(), DbBackend::Postgres);
    let namespace = format!("rbac_graphql_retry_{}", Uuid::new_v4().simple());
    admin
        .execute_unprepared(&format!("CREATE SCHEMA {namespace}"))
        .await
        .unwrap();
    // One pooled connection keeps this isolated test schema's session search
    // path for both the preflight lookup and each new owner transaction.
    let mut options = ConnectOptions::new(url);
    options.max_connections(1).min_connections(1);
    let db = Database::connect(options).await.unwrap();
    db.execute_unprepared(&format!("SET search_path TO {namespace}"))
        .await
        .unwrap();
    db.execute_unprepared(
        "CREATE TABLE roles (
            id UUID PRIMARY KEY, tenant_id UUID NOT NULL, name TEXT NOT NULL,
            slug TEXT NOT NULL, description TEXT, is_system BOOLEAN NOT NULL DEFAULT FALSE,
            updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
            UNIQUE (tenant_id, slug)
        );
        CREATE TABLE permissions (
            id UUID PRIMARY KEY, tenant_id UUID NOT NULL, resource TEXT NOT NULL,
            action TEXT NOT NULL, description TEXT, UNIQUE (tenant_id, resource, action)
        );
        CREATE TABLE role_permissions (
            id UUID PRIMARY KEY, role_id UUID NOT NULL, permission_id UUID NOT NULL,
            UNIQUE (role_id, permission_id)
        );
        CREATE TABLE user_roles (
            id UUID PRIMARY KEY, user_id UUID NOT NULL, role_id UUID NOT NULL,
            UNIQUE (user_id, role_id)
        );
        CREATE TABLE rbac_localized_presentations (
            tenant_id UUID NOT NULL, resource_kind TEXT NOT NULL, resource_key TEXT NOT NULL,
            locale TEXT NOT NULL, name TEXT NOT NULL, description TEXT,
            PRIMARY KEY (tenant_id, resource_kind, resource_key, locale)
        );
        CREATE TABLE rbac_invalidation_state (
            scope TEXT PRIMARY KEY, generation BIGINT NOT NULL, updated_at TIMESTAMPTZ NOT NULL
        );
        INSERT INTO rbac_invalidation_state VALUES ('permissions', 0, CURRENT_TIMESTAMP)",
    )
    .await
    .unwrap();
    install_static_grant_tracking(&db).await;

    let schema = test_schema(
        db.clone(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        vec![Permission::SETTINGS_MANAGE, Permission::POSTS_MANAGE],
    );
    create_editor(&schema).await;

    let holder = admin.begin().await.unwrap();
    holder
        .execute_unprepared(&format!(
            "SELECT generation FROM {namespace}.rbac_invalidation_state FOR UPDATE"
        ))
        .await
        .unwrap();

    let authority = Arc::new(DenyRetryAuthority {
        attempts: std::sync::atomic::AtomicUsize::new(0),
        locks: std::sync::atomic::AtomicUsize::new(0),
    });
    let observations = Arc::new(Mutex::new(Vec::new()));
    let writer =
        rustok_rbac::graphql::RbacGraphqlRoleWriterHandle(Arc::new(RecordingGrantNotifier {
            db: db.clone(),
            observations: observations.clone(),
            fail: false,
        }));
    let response = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        schema.execute(role_grant_update_request(&schema, "editor", "mutation($roleId: UUID!, $snapshot: String!, $metadata: String!) { updateRole(input: { expectedMetadataSnapshot: $metadata, roleId: $roleId, slug: \"editor\", name: \"Must Roll Back\", expectedGrantSnapshot: $snapshot, permissions: [\"posts:update\"]}) { success } }").await.data(RbacMutationAuthorityHandle(authority.clone())).data(writer)),
    ).await.expect("generation contention must not block GraphQL retry");
    assert_eq!(response.errors.len(), 1);
    assert!(response.errors[0].message.contains("credential revoked"));
    assert_eq!(authority.attempts.load(Ordering::SeqCst), 2);
    assert_eq!(authority.locks.load(Ordering::SeqCst), 2);
    assert!(observations.lock().unwrap().is_empty());
    holder.rollback().await.unwrap();

    let row = db
        .query_one_raw(sea_orm::Statement::from_string(
            DbBackend::Postgres,
            "SELECT name FROM roles WHERE slug = 'editor'",
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.try_get::<String>("", "name").unwrap(), "Editor");
    let grants = db.query_all_raw(sea_orm::Statement::from_string(
        DbBackend::Postgres,
        "SELECT p.action FROM roles r JOIN role_permissions rp ON rp.role_id = r.id JOIN permissions p ON p.id = rp.permission_id WHERE r.slug = 'editor'",
    )).await.unwrap();
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].try_get::<String>("", "action").unwrap(), "read");
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        2
    );

    // With contention gone, the real deferred triggers must be flushed
    // before notifying the host, without a redundant explicit increment.
    let response = schema.execute(role_grant_update_request(&schema, "editor", "mutation($roleId: UUID!, $snapshot: String!) { updateRole(input: { roleId: $roleId, slug: \"editor\", expectedGrantSnapshot: $snapshot, permissions: [\"posts:update\"]}) { success } }").await.data(rustok_rbac::graphql::RbacGraphqlRoleWriterHandle(Arc::new(
        RecordingGrantNotifier { db: db.clone(), observations: observations.clone(), fail: false }
    )))).await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    assert_eq!(*observations.lock().unwrap(), vec![(4, 4)]);
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        4
    );
    drop(schema);
    db.close().await.unwrap();
    admin
        .execute_unprepared(&format!("DROP SCHEMA {namespace} CASCADE"))
        .await
        .unwrap();
}

#[tokio::test]
async fn role_overview_is_read_only_and_shared_by_graphql_and_native() {
    use sea_orm::{DbBackend, Statement};

    let db = setup_test_db().await;
    let tenant_id = Uuid::new_v4();
    let foreign_tenant = Uuid::new_v4();
    let schema = test_schema(
        db.clone(),
        tenant_id,
        Uuid::new_v4(),
        vec![Permission::SETTINGS_READ],
    );
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO tenants (id, name, slug) VALUES (?, 'Tenant', 'tenant')",
        vec![tenant_id.into()],
    ))
    .await
    .unwrap();

    let query =
        "{ roles { id slug displayName description isSystem permissions inactivePermissions } }";
    let response = schema.execute(query).await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    assert_eq!(
        response.data.into_json().unwrap()["roles"],
        serde_json::json!([])
    );
    assert!(
        rustok_rbac::load_tenant_roles_overview_on(&db, tenant_id, None, Some("en"))
            .await
            .unwrap()
            .is_empty()
    );
    for table in ["roles", "permissions", "role_permissions"] {
        let row = db
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                format!("SELECT COUNT(*) AS count FROM {table}"),
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<i64>("", "count").unwrap(), 0);
    }
    let row = db
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT generation FROM rbac_invalidation_state WHERE scope = 'permissions'",
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.try_get::<i64>("", "generation").unwrap(), 1);

    let empty_role = Uuid::new_v4();
    let granted_role = Uuid::new_v4();
    let local_permission = Uuid::new_v4();
    let foreign_permission = Uuid::new_v4();
    for (sql, values) in [
        (
            "INSERT INTO roles (id, tenant_id, name, slug) VALUES (?, ?, 'Empty', 'empty'), (?, ?, 'Granted', 'granted')",
            vec![
                empty_role.into(),
                tenant_id.into(),
                granted_role.into(),
                tenant_id.into(),
            ],
        ),
        (
            "INSERT INTO permissions (id, tenant_id, resource, action) VALUES (?, ?, 'users', 'read'), (?, ?, 'users', 'manage')",
            vec![
                local_permission.into(),
                tenant_id.into(),
                foreign_permission.into(),
                foreign_tenant.into(),
            ],
        ),
        (
            "INSERT INTO role_permissions (id, role_id, permission_id) VALUES (?, ?, ?), (?, ?, ?)",
            vec![
                Uuid::new_v4().into(),
                granted_role.into(),
                local_permission.into(),
                Uuid::new_v4().into(),
                granted_role.into(),
                foreign_permission.into(),
            ],
        ),
    ] {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            sql,
            values,
        ))
        .await
        .unwrap();
    }
    let native = rustok_rbac::load_tenant_roles_overview_on(&db, tenant_id, None, Some("en"))
        .await
        .unwrap();
    assert_eq!(native.len(), 2);
    assert!(native[0].permissions.is_empty());
    assert_eq!(native[1].permissions, vec!["users:read"]);
    let response = schema.execute(query).await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    let data = response.data.into_json().unwrap();
    let expected = native
        .iter()
        .map(|role| {
            serde_json::json!({
                "id": role.id.map(|id| id.to_string()),
                "slug": role.slug,
                "displayName": role.display_name,
                "description": role.description,
                "isSystem": role.is_system,
                "permissions": role.permissions,
                "inactivePermissions": role.inactive_permissions,
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(data["roles"], serde_json::json!(expected));
}

#[tokio::test]
async fn role_grant_snapshot_rejects_stale_editor_and_different_identity() {
    let db = setup_test_db().await;
    let schema = test_schema(
        db.clone(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        vec![Permission::SETTINGS_MANAGE, Permission::POSTS_MANAGE],
    );
    let created = schema
        .execute(
            r#"
        mutation {
            createRole(input: {name: "Editor", slug: "editor", permissions: ["posts:read"]}) {
                role { id grantSnapshot metadataSnapshot }
            }
        }
    "#,
        )
        .await;
    assert!(created.errors.is_empty(), "{:?}", created.errors);
    let initial = created.data.into_json().unwrap();
    let role_id = initial["createRole"]["role"]["id"].as_str().unwrap();
    let snapshot = initial["createRole"]["role"]["grantSnapshot"]
        .as_str()
        .unwrap();
    let metadata = initial["createRole"]["role"]["metadataSnapshot"]
        .as_str()
        .unwrap();
    let listed = schema.execute("{ roles { slug grantSnapshot } }").await;
    assert!(listed.errors.is_empty(), "{:?}", listed.errors);
    let listed = listed.data.into_json().unwrap();
    assert_eq!(listed["roles"][0]["grantSnapshot"], snapshot);

    let first = schema
        .execute(format!(
            r#"
        mutation {{
            updateRole(input: {{slug: "editor", roleId: "{role_id}", permissions: ["posts:update"],
                expectedGrantSnapshot: "{snapshot}"}}) {{ role {{ grantSnapshot }} }}
        }}
    "#
        ))
        .await;
    assert!(first.errors.is_empty(), "{:?}", first.errors);
    let first = first.data.into_json().unwrap();
    let current = first["updateRole"]["role"]["grantSnapshot"]
        .as_str()
        .unwrap();
    assert_ne!(snapshot, current);
    let unrelated = format!("{}:{}", Uuid::new_v4(), current.rsplit_once(':').unwrap().1);
    for expected in [snapshot, unrelated.as_str()] {
        let stale = schema.execute(format!(r#"
            mutation {{
                updateRole(input: {{slug: "editor", roleId: "{role_id}", name: "Stale", permissions: [],
                    expectedMetadataSnapshot: "{metadata}", expectedGrantSnapshot: "{expected}"}}) {{ success }}
            }}
        "#)).await;
        assert_eq!(stale.errors.len(), 1);
        assert!(stale.errors[0].message.contains("Role permissions changed"));
    }
    assert_eq!(
        editor_state(&db).await,
        ("Editor".to_string(), vec!["posts:update".to_string()])
    );
}

#[tokio::test]
async fn role_grant_replacement_requires_a_paired_snapshot() {
    let db = setup_test_db().await;
    let schema = test_schema(
        db.clone(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        vec![Permission::SETTINGS_MANAGE, Permission::POSTS_MANAGE],
    );
    create_editor(&schema).await;
    let role = listed_role(&schema, "editor").await;
    let role_id = role["id"].as_str().unwrap();
    let before = editor_state(&db).await;
    let generation = rustok_rbac::read_permission_invalidation_generation(&db)
        .await
        .unwrap();

    for (fields, message) in [
        ("permissions: []", "is required"),
        (
            "permissions: [], expectedGrantSnapshot: null",
            "is required",
        ),
        (
            r#"permissions: [], expectedGrantSnapshot: "invalid""#,
            "is not a valid",
        ),
        (
            r#"expectedGrantSnapshot: "11111111-1111-4111-8111-111111111111:0""#,
            "can only accompany",
        ),
    ] {
        let response = schema
            .execute(format!(
                r#"
                mutation {{
                    updateRole(input: {{slug: "editor", roleId: "{role_id}", name: "Do not save", {fields}}}) {{
                        success
                    }}
                }}
            "#
            ))
            .await;
        assert_eq!(response.errors.len(), 1);
        assert!(
            response.errors[0].message.contains(message),
            "{:?}",
            response.errors
        );
        assert_eq!(editor_state(&db).await, before);
        assert_eq!(
            rustok_rbac::read_permission_invalidation_generation(&db)
                .await
                .unwrap(),
            generation,
        );
    }

    let response = schema
        .execute(role_metadata_request(&schema, "editor", r#"mutation($roleId: UUID!, $metadata: String!) { updateRole(input: { expectedMetadataSnapshot: $metadata, roleId: $roleId, slug: "editor", name: "Renamed"}) { success } }"#).await)
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    assert_eq!(editor_state(&db).await, ("Renamed".to_string(), before.1));
}

#[tokio::test]
async fn role_delete_preserves_artifact_grants_and_operation_history() {
    let db = setup_test_db().await;
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let schema = test_schema(
        db.clone(),
        tenant,
        actor,
        vec![Permission::SETTINGS_MANAGE, Permission::POSTS_MANAGE],
    );
    create_editor(&schema).await;
    let role = listed_role(&schema, "editor").await;
    let role_id: Uuid = role["id"].as_str().unwrap().parse().unwrap();
    let permission = Uuid::new_v4();
    let receipt_id = Uuid::new_v4();
    db.execute_raw(sea_orm::Statement::from_sql_and_values(
        sea_orm::DbBackend::Sqlite,
        "INSERT INTO rbac_artifact_role_permissions
            (id, tenant_id, role_id, artifact_permission_id, permission_scope_key, granted_by_actor_id)
         VALUES (?, ?, ?, ?, 'platform', ?)",
        [Uuid::new_v4().into(), tenant.into(), role_id.into(), permission.into(), actor.into()],
    ))
    .await
    .unwrap();
    db.execute_raw(sea_orm::Statement::from_sql_and_values(
        sea_orm::DbBackend::Sqlite,
        "INSERT INTO rbac_artifact_role_permission_operations
            (id, tenant_id, idempotency_key, role_id, artifact_permission_id, permission_scope_key, actor_id, granted)
         VALUES (?, ?, 'artifact-grant', ?, ?, 'platform', ?, TRUE)",
        [receipt_id.into(), tenant.into(), role_id.into(), permission.into(), actor.into()],
    ))
    .await
    .unwrap();
    let generation = rustok_rbac::read_permission_invalidation_generation(&db)
        .await
        .unwrap();

    let blocked = schema.execute(role_deletion_request(&role)).await;
    assert_eq!(blocked.errors.len(), 1);
    assert!(
        blocked.errors[0]
            .message
            .contains("active artifact permissions")
    );
    let grant_count = db
        .query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DbBackend::Sqlite,
            "SELECT COUNT(*) AS count FROM rbac_artifact_role_permissions",
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(grant_count.try_get::<i64>("", "count").unwrap(), 1);

    // Represent the state after explicit revocation; the original receipt remains.
    db.execute_unprepared("DELETE FROM rbac_artifact_role_permissions")
        .await
        .unwrap();
    let blocked = schema.execute(role_deletion_request(&role)).await;
    assert_eq!(blocked.errors.len(), 1);
    assert!(
        blocked.errors[0]
            .message
            .contains("retained artifact permission operation history")
    );
    let receipt = db.query_one_raw(sea_orm::Statement::from_string(
        sea_orm::DbBackend::Sqlite,
        "SELECT id FROM rbac_artifact_role_permission_operations WHERE idempotency_key = 'artifact-grant'",
    )).await.unwrap().unwrap();
    assert_eq!(receipt.try_get::<Uuid>("", "id").unwrap(), receipt_id);
    assert_eq!(listed_role(&schema, "editor").await, role);
    assert_eq!(
        editor_state(&db).await,
        ("Editor".to_string(), vec!["posts:read".to_string()])
    );
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        generation
    );
}

#[tokio::test]
async fn role_delete_requires_explicit_native_grant_removal() {
    let db = setup_test_db().await;
    let tenant = Uuid::new_v4();
    let schema = test_schema(
        db.clone(),
        tenant,
        Uuid::new_v4(),
        vec![Permission::SETTINGS_MANAGE, Permission::POSTS_MANAGE],
    );
    create_editor(&schema).await;
    let role = listed_role(&schema, "editor").await;
    let role_id: Uuid = role["id"].as_str().unwrap().parse().unwrap();
    db.execute_raw(sea_orm::Statement::from_sql_and_values(
        sea_orm::DbBackend::Sqlite,
        "INSERT INTO rbac_native_role_permissions VALUES (?, ?, 'native:partner_reports:approve')",
        [tenant.into(), role_id.into()],
    ))
    .await
    .unwrap();
    let blocked = schema.execute(role_deletion_request(&role)).await;
    assert_eq!(blocked.errors.len(), 1);
    assert!(
        blocked.errors[0]
            .message
            .contains("native module permissions")
    );
    assert_eq!(listed_role(&schema, "editor").await, role);
    db.execute_unprepared("DELETE FROM rbac_native_role_permissions")
        .await
        .unwrap();
    let deleted = schema.execute(role_deletion_request(&role)).await;
    assert!(deleted.errors.is_empty(), "{:?}", deleted.errors);
}

#[tokio::test]
async fn stale_delete_confirmation_cannot_touch_a_replacement_role() {
    let db = setup_test_db().await;
    let schema = test_schema(
        db.clone(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        vec![Permission::SETTINGS_MANAGE, Permission::POSTS_MANAGE],
    );
    create_editor(&schema).await;
    let original = listed_role(&schema, "editor").await;
    let original_id = original["id"].as_str().unwrap();
    let deleted = schema.execute(role_deletion_request(&original)).await;
    assert!(deleted.errors.is_empty(), "{:?}", deleted.errors);
    assert_eq!(
        deleted.data.into_json().unwrap()["deleteRole"]["roleId"],
        original_id
    );
    create_editor(&schema).await;
    let replacement = listed_role(&schema, "editor").await;
    assert_ne!(replacement["id"], original["id"]);
    let generation = rustok_rbac::read_permission_invalidation_generation(&db)
        .await
        .unwrap();

    let stale = schema.execute(role_deletion_request(&original)).await;
    assert_eq!(stale.errors.len(), 1);
    assert!(stale.errors[0].message.contains("role identity changed"));
    let missing = schema
        .execute(r#"mutation { deleteRole(slug: "editor") { success } }"#)
        .await;
    assert_eq!(missing.errors.len(), 1);
    let nil = schema
        .execute(role_deletion_request_for_id(
            &replacement,
            &Uuid::nil().to_string(),
        ))
        .await;
    assert_eq!(nil.errors.len(), 1);
    assert!(nil.errors[0].message.contains("non-nil role ID"));
    assert_eq!(listed_role(&schema, "editor").await, replacement);
    assert_eq!(
        editor_state(&db).await,
        ("Editor".to_string(), vec!["posts:read".to_string()])
    );
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        generation
    );
}

#[tokio::test]
async fn stale_delete_confirmation_cannot_remove_a_role_with_changed_metadata_or_grants() {
    let db = setup_test_db().await;
    let schema = test_schema(
        db.clone(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        vec![Permission::SETTINGS_MANAGE, Permission::POSTS_MANAGE],
    );
    create_editor(&schema).await;
    let before_rename = listed_role(&schema, "editor").await;
    let rename = r#"mutation($roleId: UUID!, $metadata: String!) {
        updateRole(input: {slug: "editor", roleId: $roleId, name: "Renamed",
            expectedMetadataSnapshot: $metadata}) { success }
    }"#;
    let renamed = schema
        .execute(role_metadata_request(&schema, "editor", rename).await)
        .await;
    assert!(renamed.errors.is_empty(), "{:?}", renamed.errors);
    let stale = schema.execute(role_deletion_request(&before_rename)).await;
    assert_eq!(stale.errors.len(), 1);
    assert!(stale.errors[0].message.contains("Role changed"));

    let before_grants = listed_role(&schema, "editor").await;
    let grant_edit = r#"mutation($roleId: UUID!, $snapshot: String!) {
        updateRole(input: {slug: "editor", roleId: $roleId, permissions: ["posts:update"],
            expectedGrantSnapshot: $snapshot}) { success }
    }"#;
    let granted = schema
        .execute(role_grant_update_request(&schema, "editor", grant_edit).await)
        .await;
    assert!(granted.errors.is_empty(), "{:?}", granted.errors);
    let generation = rustok_rbac::read_permission_invalidation_generation(&db)
        .await
        .unwrap();
    let stale = schema.execute(role_deletion_request(&before_grants)).await;
    assert_eq!(stale.errors.len(), 1);
    assert!(stale.errors[0].message.contains("Role changed"));
    assert_eq!(
        editor_state(&db).await,
        ("Renamed".to_string(), vec!["posts:update".to_string()])
    );
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        generation
    );

    let latest = listed_role(&schema, "editor").await;
    let deleted = schema.execute(role_deletion_request(&latest)).await;
    assert!(deleted.errors.is_empty(), "{:?}", deleted.errors);
    assert_eq!(
        deleted.data.into_json().unwrap()["deleteRole"]["roleId"],
        latest["id"]
    );
}

#[tokio::test]
async fn stale_metadata_edit_cannot_touch_a_replacement_role() {
    let db = setup_test_db().await;
    let schema = test_schema(
        db.clone(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        vec![Permission::SETTINGS_MANAGE, Permission::POSTS_MANAGE],
    );
    create_editor(&schema).await;
    let original = listed_role(&schema, "editor").await;
    let original_id = original["id"].as_str().unwrap();
    let deleted = schema.execute(role_deletion_request(&original)).await;
    assert!(deleted.errors.is_empty(), "{:?}", deleted.errors);
    create_editor(&schema).await;

    let replacement = listed_role(&schema, "editor").await;
    let replacement_id = replacement["id"].as_str().unwrap();
    assert_ne!(original_id, replacement_id);
    let generation = rustok_rbac::read_permission_invalidation_generation(&db)
        .await
        .unwrap();
    let document = r#"mutation($roleId: UUID!, $metadata: String!) {
        updateRole(input: { expectedMetadataSnapshot: $metadata, slug: "editor", roleId: $roleId, name: "Updated", description: "New copy"}) {
            success role { id description }
        }
    }"#;
    let stale = schema
        .execute(role_metadata_request_for_id(
            document,
            original_id,
            original["metadataSnapshot"].as_str().unwrap(),
        ))
        .await;
    assert_eq!(stale.errors.len(), 1);
    assert!(stale.errors[0].message.contains("role identity changed"));
    let missing = schema
        .execute(
            r#"mutation { updateRole(input: {slug: "editor", name: "Missing ID"}) { success } }"#,
        )
        .await;
    assert_eq!(missing.errors.len(), 1);
    let nil = schema
        .execute(role_metadata_request_for_id(
            document,
            &Uuid::nil().to_string(),
            original["metadataSnapshot"].as_str().unwrap(),
        ))
        .await;
    assert_eq!(nil.errors.len(), 1);
    assert!(nil.errors[0].message.contains("non-nil role ID"));
    assert_eq!(listed_role(&schema, "editor").await, replacement);
    let exact = schema
        .execute(role_metadata_request_for_id(
            document,
            replacement_id,
            replacement["metadataSnapshot"].as_str().unwrap(),
        ))
        .await;
    assert!(exact.errors.is_empty(), "{:?}", exact.errors);
    let exact = exact.data.into_json().unwrap();
    assert_eq!(exact["updateRole"]["role"]["id"], replacement_id);
    assert_eq!(exact["updateRole"]["role"]["description"], "New copy");
    assert_eq!(
        editor_state(&db).await,
        ("Updated".to_string(), vec!["posts:read".to_string()])
    );
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        generation
    );
}

#[tokio::test]
async fn stale_role_metadata_rejects_the_entire_edit_without_changing_grants() {
    let db = setup_test_db().await;
    let schema = test_schema(
        db.clone(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        vec![Permission::SETTINGS_MANAGE, Permission::POSTS_MANAGE],
    );
    create_editor(&schema).await;
    let role = listed_role(&schema, "editor").await;
    let role_id = role["id"].as_str().unwrap();
    let metadata = role["metadataSnapshot"].as_str().unwrap();
    let grant_snapshot = role["grantSnapshot"].as_str().unwrap();
    let generation = rustok_rbac::read_permission_invalidation_generation(&db)
        .await
        .unwrap();

    let rename = r#"mutation($roleId: UUID!, $metadata: String!) {
        updateRole(input: {slug: "editor", roleId: $roleId, name: "First edit",
            expectedMetadataSnapshot: $metadata}) { role { metadataSnapshot grantSnapshot } }
    }"#;
    let result = schema
        .execute(role_metadata_request_for_id(rename, role_id, metadata))
        .await;
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    let result = result.data.into_json().unwrap();
    let winning_metadata = result["updateRole"]["role"]["metadataSnapshot"]
        .as_str()
        .unwrap();
    assert_ne!(winning_metadata, metadata);
    assert_eq!(
        result["updateRole"]["role"]["grantSnapshot"],
        grant_snapshot
    );
    assert_eq!(
        listed_role(&schema, "editor").await["metadataSnapshot"],
        winning_metadata
    );

    let stale = schema
        .execute(format!(
            r#"mutation {{
        updateRole(input: {{slug: "editor", roleId: "{role_id}", name: "Stale edit",
            expectedMetadataSnapshot: "{metadata}", permissions: [],
            expectedGrantSnapshot: "{grant_snapshot}"}}) {{ success }}
    }}"#
        ))
        .await;
    assert_eq!(stale.errors.len(), 1);
    assert!(stale.errors[0].message.contains("Role metadata changed"));
    assert_eq!(
        editor_state(&db).await,
        ("First edit".to_string(), vec!["posts:read".to_string()])
    );
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        generation
    );

    let unbound = schema
        .execute(format!(
            r#"mutation {{
        updateRole(input: {{slug: "editor", roleId: "{role_id}", description: null}}) {{ success }}
    }}"#
        ))
        .await;
    assert_eq!(unbound.errors.len(), 1);
    assert!(
        unbound.errors[0]
            .message
            .contains("expectedMetadataSnapshot is required")
    );

    let grant_only = schema
        .execute(format!(
            r#"mutation {{
        updateRole(input: {{slug: "editor", roleId: "{role_id}", permissions: [],
            expectedGrantSnapshot: "{grant_snapshot}"}}) {{ role {{ metadataSnapshot }} }}
    }}"#
        ))
        .await;
    assert!(grant_only.errors.is_empty(), "{:?}", grant_only.errors);
    assert_eq!(
        grant_only.data.into_json().unwrap()["updateRole"]["role"]["metadataSnapshot"],
        winning_metadata
    );
}

struct NativeGrantFixtureModule;

impl rustok_core::MigrationSource for NativeGrantFixtureModule {
    fn migrations(&self) -> Vec<Box<dyn sea_orm_migration::MigrationTrait>> {
        Vec::new()
    }
}

impl rustok_core::RusToKModule for NativeGrantFixtureModule {
    fn slug(&self) -> &'static str {
        "partner_reports"
    }
    fn name(&self) -> &'static str {
        "Partner Reports"
    }
    fn description(&self) -> &'static str {
        "Native grant fixture"
    }
    fn version(&self) -> &'static str {
        "0.1.0"
    }
    fn register_runtime_extensions(
        &self,
        extensions: &mut rustok_core::ModuleRuntimeExtensions,
    ) -> rustok_core::Result<()> {
        rustok_rbac_ports::embedded::NativePermissionDeclarations::register(
            extensions,
            &["approve"],
        )
    }
}

#[derive(Default)]
struct NativeGrantTestWriter(std::sync::Mutex<Vec<u64>>);

#[async_trait::async_trait]
impl rustok_rbac::graphql::RbacGraphqlRoleWriter for NativeGrantTestWriter {
    async fn role_permissions_committed(
        &self,
        _tenant_id: &Uuid,
        _role_id: &Uuid,
        generation: u64,
    ) -> Result<(), RbacGraphqlRoleWriteError> {
        self.0.lock().unwrap().push(generation);
        Ok(())
    }
}

#[tokio::test]
async fn native_role_permission_writer_checks_host_authority_and_replays_exactly() {
    use rustok_core::MigrationSource;
    use sea_orm::{DbBackend, Statement, TransactionTrait};
    use std::{
        collections::{BTreeMap, BTreeSet},
        sync::Arc,
    };
    let db = setup_test_db().await;
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let role = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO tenants (id, name, slug) VALUES (?, 'Tenant', 'tenant')",
        [tenant.into()],
    ))
    .await
    .unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO roles (id, tenant_id, name, slug) VALUES (?, ?, 'Editor', 'editor')",
        [role.into(), tenant.into()],
    ))
    .await
    .unwrap();
    let tx = db.begin().await.unwrap();
    rustok_rbac::RbacModule
        .migrations()
        .into_iter()
        .find(|migration| {
            migration.name() == "m20261214_900002_create_rbac_native_grant_operations"
        })
        .unwrap()
        .up(&sea_orm_migration::SchemaManager::new(&tx))
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let writer = Arc::new(NativeGrantTestWriter::default());
    let extensions = Arc::new(
        rustok_core::ModuleRegistry::new()
            .register(NativeGrantFixtureModule)
            .build_runtime_extensions()
            .unwrap(),
    );
    let schema = |kind, admitted: Vec<Permission>, live: Vec<Permission>, enabled, deny_commit| {
        let auth = AuthContext {
            user_id: actor,
            session_id: Uuid::new_v4(),
            tenant_id: tenant,
            permissions: admitted,
            client_id: None,
            scopes: Vec::new(),
            grant_type: "direct".to_string(),
        };
        let enabled_modules = if enabled {
            BTreeSet::from(["partner_reports".to_string()])
        } else {
            BTreeSet::new()
        };
        let availability =
            rustok_rbac::PermissionAvailability::new(BTreeMap::new(), enabled_modules);
        Schema::build(RbacQuery, RbacMutation, EmptySubscription)
            .data(db.clone())
            .data(auth)
            .data(AuthPrincipalContext::new(kind))
            .data(TenantContext {
                id: tenant,
                name: "Tenant".into(),
                slug: "tenant".into(),
                domain: None,
                settings: serde_json::json!({}),
                default_locale: "en".into(),
                is_active: true,
            })
            .data(extensions.clone())
            .data(test_authority(live, Some(availability), deny_commit))
            .data(rustok_rbac::graphql::RbacGraphqlRoleWriterHandle(
                writer.clone(),
            ))
            .finish()
    };
    let mutation = |request: Uuid, role_id: Uuid, key: &str, granted: bool| {
        format!(
            r#"mutation {{
            setNativeRolePermission(input: {{requestId: "{request}", roleId: "{role_id}", permissionKey: "{key}", granted: {granted}}}) {{
                changed replayed
            }}
        }}"#
        )
    };
    let key = "native:partner_reports:approve";
    let manage = vec![Permission::MODULES_MANAGE];
    let ordinary = vec![Permission::USERS_MANAGE];
    let direct = AuthPrincipalKind::DirectUser;
    let baseline = rustok_rbac::read_permission_invalidation_generation(&db)
        .await
        .unwrap();

    for (kind, admitted, live, enabled, deny_commit) in [
        (
            AuthPrincipalKind::DelegatedUser,
            manage.clone(),
            manage.clone(),
            true,
            false,
        ),
        (direct, ordinary.clone(), manage.clone(), true, false),
        (direct, manage.clone(), ordinary, true, false),
        (direct, manage.clone(), manage.clone(), false, false),
        (direct, manage.clone(), manage.clone(), true, true),
    ] {
        let denied = schema(kind, admitted, live, enabled, deny_commit)
            .execute(mutation(Uuid::new_v4(), role, key, true))
            .await;
        assert_eq!(denied.errors.len(), 1);
    }
    let admin = schema(direct, manage.clone(), manage.clone(), true, false);
    for (target, denied_key) in [
        (role, "native:partner_reports:unknown"),
        (Uuid::new_v4(), key),
    ] {
        assert!(
            !admin
                .execute(mutation(Uuid::new_v4(), target, denied_key, true))
                .await
                .errors
                .is_empty()
        );
    }
    for table in [
        "rbac_native_role_permissions",
        "rbac_native_role_permission_operations",
    ] {
        assert!(
            db.query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                format!("SELECT 1 FROM {table}")
            ))
            .await
            .unwrap()
            .is_none()
        );
    }
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        baseline
    );
    db.execute_unprepared(
        "CREATE TRIGGER ignore_native_receipt BEFORE INSERT ON rbac_native_role_permission_operations
         FOR EACH ROW BEGIN SELECT RAISE(IGNORE); END",
    ).await.unwrap();
    let suppressed = admin
        .execute(mutation(Uuid::new_v4(), role, key, true))
        .await;
    assert_eq!(suppressed.errors.len(), 1);
    assert!(
        db.query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT 1 FROM rbac_native_role_permissions"
        ))
        .await
        .unwrap()
        .is_none()
    );
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        baseline
    );
    db.execute_unprepared("DROP TRIGGER ignore_native_receipt")
        .await
        .unwrap();

    // Older deployments need the owner settlement check even before the
    // immutable-receipt migration is applied. Simulate a late grant trigger.
    db.execute_unprepared(
        "CREATE TRIGGER erase_native_receipt AFTER INSERT ON rbac_native_role_permissions
         FOR EACH ROW BEGIN DELETE FROM rbac_native_role_permission_operations; END",
    )
    .await
    .unwrap();
    let erased = admin
        .execute(mutation(Uuid::new_v4(), role, key, true))
        .await;
    assert_eq!(erased.errors.len(), 1);
    for table in [
        "rbac_native_role_permissions",
        "rbac_native_role_permission_operations",
    ] {
        assert!(
            db.query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                format!("SELECT 1 FROM {table}")
            ))
            .await
            .unwrap()
            .is_none()
        );
    }
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        baseline
    );
    db.execute_unprepared("DROP TRIGGER erase_native_receipt")
        .await
        .unwrap();
    let migration = db.begin().await.unwrap();
    rustok_rbac::RbacModule
        .migrations()
        .into_iter()
        .find(|m| m.name() == "m20261223_900001_preserve_native_grant_receipts")
        .unwrap()
        .up(&sea_orm_migration::SchemaManager::new(&migration))
        .await
        .unwrap();
    migration.commit().await.unwrap();

    let grant = Uuid::new_v4();
    let created = admin.execute(mutation(grant, role, key, true)).await;
    assert!(created.errors.is_empty(), "{:?}", created.errors);
    assert_eq!(
        created.data.into_json().unwrap()["setNativeRolePermission"],
        serde_json::json!({"changed": true, "replayed": false})
    );
    let noop = admin
        .execute(mutation(Uuid::new_v4(), role, key, true))
        .await;
    assert!(noop.errors.is_empty(), "{:?}", noop.errors);
    assert_eq!(
        noop.data.into_json().unwrap()["setNativeRolePermission"],
        serde_json::json!({"changed": false, "replayed": false})
    );

    let disabled = schema(direct, manage.clone(), manage, false, false);
    let removed = disabled
        .execute(mutation(Uuid::new_v4(), role, key, false))
        .await;
    assert!(removed.errors.is_empty(), "{:?}", removed.errors);
    assert_eq!(
        removed.data.into_json().unwrap()["setNativeRolePermission"],
        serde_json::json!({"changed": true, "replayed": false})
    );
    let replay = admin.execute(mutation(grant, role, key, true)).await;
    assert!(replay.errors.is_empty(), "{:?}", replay.errors);
    assert_eq!(
        replay.data.into_json().unwrap()["setNativeRolePermission"],
        serde_json::json!({"changed": true, "replayed": true})
    );
    assert!(
        !admin
            .execute(mutation(grant, role, key, false))
            .await
            .errors
            .is_empty()
    );
    assert!(
        db.query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT 1 FROM rbac_native_role_permissions"
        ))
        .await
        .unwrap()
        .is_none()
    );
    assert_eq!(*writer.0.lock().unwrap(), [baseline + 1, baseline + 2]);
    assert_eq!(
        rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap(),
        baseline + 2
    );
}
