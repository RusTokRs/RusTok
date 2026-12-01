use rustok_cache::CacheService;
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, TransactionTrait};

use crate::error::{Error, Result};
use crate::models::users;

use super::rbac_cache_invalidation::publish_all_rbac_invalidation;
use super::rbac_invalidation_generation::flush_rbac_static_relation_generation;
use super::rbac_runtime::invalidate_all_user_permissions_cache;
use super::rbac_service::RbacService;

impl RbacService {
    /// Build a read-only seeding plan for missing canonical default roles.
    pub async fn plan_system_role_repair(
        db: &DatabaseConnection,
        tenant_id: Option<uuid::Uuid>,
    ) -> Result<rustok_rbac::RbacSystemRoleRepairReport> {
        Self::record_system_role_repair_entrypoint("plan_system_role_repair");
        rustok_rbac::plan_system_role_repair(db, tenant_id)
            .await
            .map_err(|error| Error::Message(error.to_string()))
    }

    /// Seed missing canonical default role records and invalidate every affected
    /// permission snapshot after commit, locally and across replicas.
    /// Existing role grants are tenant-owned database state and are not rewritten.
    pub async fn repair_system_roles_committed(
        db: &DatabaseConnection,
        cache_service: &CacheService,
        tenant_id: Option<uuid::Uuid>,
    ) -> Result<rustok_rbac::RbacSystemRoleRepairReport> {
        Self::record_system_role_repair_entrypoint("repair_system_roles_committed");
        let tx = db.begin().await?;
        let mut report = rustok_rbac::apply_system_role_repair_in_transaction(&tx, tenant_id)
            .await
            .map_err(|error| Error::Message(error.to_string()))?;

        let mut effective_affected_users = Vec::with_capacity(report.affected_users.len());
        for affected in report.affected_users.drain(..) {
            let belongs_to_role_tenant = users::Entity::find_by_id(affected.user_id)
                .filter(users::Column::TenantId.eq(affected.tenant_id))
                .one(&tx)
                .await?
                .is_some();
            if belongs_to_role_tenant {
                effective_affected_users.push(affected);
            }
        }

        // Static grant triggers own the watermark, including seed grants on
        // roles without members. Do not reserve an additional generation.
        let durable_generation = if report.role_permission_links_added != 0
            || report.role_permission_links_removed != 0
        {
            Some(flush_rbac_static_relation_generation(&tx).await?)
        } else {
            None
        };
        if let Err(error) = tx.commit().await {
            // A failed commit acknowledgement is not proof of rollback.
            // Expire local authority but never publish an unconfirmed generation.
            if durable_generation.is_some() {
                invalidate_all_user_permissions_cache().await;
            }
            return Err(error.into());
        }
        report.applied = true;

        if durable_generation.is_some() {
            invalidate_all_user_permissions_cache().await;
        }
        if let Some(durable_generation) = durable_generation
            && let Err(error) =
                publish_all_rbac_invalidation(cache_service, durable_generation).await
        {
            tracing::warn!(
                %error,
                durable_generation,
                "System-role repair fast RBAC invalidation fan-out failed; durable generation reconciliation will recover"
            );
            rustok_telemetry::metrics::record_event_error(
                "rbac.permissions.durable_generation.v1",
                "post_commit_fanout",
            );
        }
        report.affected_users = effective_affected_users;
        report.runtime_restart_required = false;
        Ok(report)
    }

    fn record_system_role_repair_entrypoint(entry_point: &str) {
        rustok_telemetry::metrics::record_module_entrypoint_call("rbac", entry_point, "library");
    }
}

#[cfg(test)]
mod tests {
    use super::RbacService;
    use crate::models::{
        _entities::{permissions, role_permissions, roles, user_roles},
        tenants, users,
    };
    use crate::services::rbac_invalidation_generation::read_rbac_invalidation_generation;
    use chrono::Utc;
    use rustok_api::Permission;
    use rustok_cache::CacheService;
    use rustok_core::{UserRole, UserStatus};
    use rustok_migrations::SqliteTestMigrator as Migrator;
    use rustok_test_utils::db::setup_test_db_with_migrations;
    use sea_orm::{ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, Set};

    async fn insert_tenant(db: &impl ConnectionTrait, tenant_slug: &str) -> uuid::Uuid {
        let tenant_id = rustok_core::generate_id();
        tenants::Entity::insert(tenants::ActiveModel {
            id: Set(tenant_id),
            name: Set("Repair test tenant".to_string()),
            slug: Set(tenant_slug.to_string()),
            domain: Set(None),
            settings: Set(serde_json::json!({})),
            default_locale: Set("en".to_string()),
            is_active: Set(true),
            created_at: Set(Utc::now().into()),
            updated_at: Set(Utc::now().into()),
        })
        .exec(db)
        .await
        .expect("failed to insert tenant");
        tenant_id
    }

    async fn insert_user(
        db: &impl ConnectionTrait,
        tenant_id: uuid::Uuid,
        email: &str,
    ) -> uuid::Uuid {
        let user_id = rustok_core::generate_id();
        users::Entity::insert(users::ActiveModel {
            failed_login_count: Set(0),
            locked_until: Set(None),
            password_changed_at: Set(None),
            recovery_revision: sea_orm::ActiveValue::NotSet,
            id: Set(user_id),
            tenant_id: Set(tenant_id),
            email: Set(email.to_string()),
            password_hash: Set("hash".to_string()),
            name: Set(None),
            status: Set(UserStatus::Active),
            email_verified_at: Set(None),
            last_login_at: Set(None),
            metadata: Set(serde_json::json!({})),
            created_at: Set(Utc::now().into()),
            updated_at: Set(Utc::now().into()),
        })
        .exec(db)
        .await
        .expect("failed to insert user");
        user_id
    }

    #[tokio::test]
    async fn committed_repair_seeds_missing_system_roles_without_rewriting_grants() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let tenant_id = insert_tenant(&db, "system-role-repair-cache").await;
        let other_tenant_id = insert_tenant(&db, "system-role-repair-cache-other").await;
        let first_user = insert_user(&db, tenant_id, "repair-first@example.com").await;
        let second_user = insert_user(&db, tenant_id, "repair-second@example.com").await;
        let cross_tenant_user =
            insert_user(&db, other_tenant_id, "repair-cross-tenant@example.com").await;

        for user_id in [first_user, second_user] {
            RbacService::assign_role_permissions(&db, &user_id, &tenant_id, UserRole::Manager)
                .await
                .expect("manager assignment should succeed");
        }

        let manager_role = roles::Entity::find()
            .filter(roles::Column::TenantId.eq(tenant_id))
            .filter(roles::Column::Slug.eq(UserRole::Manager.to_string()))
            .one(&db)
            .await
            .expect("failed to load manager role")
            .expect("manager role should exist");
        assert!(
            user_roles::Entity::insert(user_roles::ActiveModel {
                id: Set(rustok_core::generate_id()),
                user_id: Set(cross_tenant_user),
                role_id: Set(manager_role.id),
            })
            .exec(&db)
            .await
            .is_err()
        );

        let stale_permission_id = rustok_core::generate_id();
        permissions::Entity::insert(permissions::ActiveModel {
            id: Set(stale_permission_id),
            tenant_id: Set(tenant_id),
            resource: Set(Permission::SETTINGS_MANAGE.resource.to_string()),
            action: Set(Permission::SETTINGS_MANAGE.action.to_string()),
            description: Set(None),
            created_at: Set(Utc::now().into()),
        })
        .exec(&db)
        .await
        .expect("failed to insert stale permission");
        role_permissions::Entity::insert(role_permissions::ActiveModel {
            id: Set(rustok_core::generate_id()),
            role_id: Set(manager_role.id),
            permission_id: Set(stale_permission_id),
        })
        .exec(&db)
        .await
        .expect("failed to insert stale role permission");

        for user_id in [first_user, second_user] {
            RbacService::invalidate_user_rbac_caches(&tenant_id, &user_id).await;
            assert!(
                RbacService::has_permission(
                    &db,
                    &tenant_id,
                    &user_id,
                    &Permission::SETTINGS_MANAGE,
                )
                .await
                .expect("primed permission lookup should succeed")
            );
        }
        let baseline = read_rbac_invalidation_generation(&db).await.unwrap();

        let system_roles_before = roles::Entity::find()
            .filter(roles::Column::TenantId.eq(tenant_id))
            .filter(roles::Column::IsSystem.eq(true))
            .all(&db)
            .await
            .expect("load system roles before repair");
        let missing_before = ["super_admin", "admin", "manager", "customer"]
            .iter()
            .filter(|slug| !system_roles_before.iter().any(|role| role.slug == **slug))
            .count() as u64;
        assert!(
            missing_before > 0,
            "fixture must leave built-in roles unseeded"
        );

        let cache_service = CacheService::from_url(None);
        let report =
            RbacService::repair_system_roles_committed(&db, &cache_service, Some(tenant_id))
                .await
                .expect("committed repair should succeed");

        assert!(report.applied);
        assert_eq!(report.roles_created, missing_before);
        assert!(report.role_permission_links_added > 0);
        // The persisted grant graph is tenant-owned state: repair seeds
        // missing role records but never rewrites existing grants. The
        // namespace watermark still advances for actual new grant links.
        assert_eq!(report.role_permission_links_removed, 0);
        assert!(report.affected_users.is_empty());
        assert!(!report.runtime_restart_required);
        let committed_generation = baseline + report.role_permission_links_added;
        assert_eq!(
            read_rbac_invalidation_generation(&db).await.unwrap(),
            committed_generation
        );
        let repeat =
            RbacService::repair_system_roles_committed(&db, &cache_service, Some(tenant_id))
                .await
                .expect("repeated repair should succeed");
        assert_eq!(repeat.changes_total(), 0);
        assert_eq!(
            read_rbac_invalidation_generation(&db).await.unwrap(),
            committed_generation
        );

        for user_id in [first_user, second_user] {
            assert!(
                RbacService::has_permission(
                    &db,
                    &tenant_id,
                    &user_id,
                    &Permission::SETTINGS_MANAGE,
                )
                .await
                .expect("post-repair permission lookup should succeed"),
                "persisted SETTINGS_MANAGE grant must survive repair"
            );
        }

        let system_roles_after = roles::Entity::find()
            .filter(roles::Column::TenantId.eq(tenant_id))
            .filter(roles::Column::IsSystem.eq(true))
            .all(&db)
            .await
            .expect("load system roles after repair");
        for slug in ["super_admin", "admin", "manager", "customer"] {
            assert!(
                system_roles_after.iter().any(|role| role.slug == slug),
                "repair must seed built-in role `{slug}`"
            );
        }
    }
}
