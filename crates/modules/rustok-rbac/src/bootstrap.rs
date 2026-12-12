use std::collections::HashSet;

use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement, TransactionTrait};
use thiserror::Error;
use uuid::Uuid;

use rustok_api::Permission;
use rustok_core::{Rbac, UserRole};

#[derive(Debug, Error)]
pub enum RbacRoleAssignmentError {
    #[error("RBAC role assignment database error: {0}")]
    Database(String),
    /// A caller-owned statement failure, preserving the original driver code.
    /// Begin, commit and rollback diagnostics must not enter this variant.
    #[error("RBAC role assignment statement failed: {0}")]
    Statement(#[source] sea_orm::DbErr),
    #[error("RBAC role assignment did not persist {0}")]
    MissingPersistedRecord(&'static str),
    #[error("RBAC user {user_id} belongs to tenant {actual_tenant_id}, not {expected_tenant_id}")]
    UserTenantMismatch {
        user_id: Uuid,
        expected_tenant_id: Uuid,
        actual_tenant_id: Uuid,
    },
    #[error("RBAC role assignment does not support database backend {0}")]
    UnsupportedBackend(&'static str),
    #[error(
        "RBAC built-in role slug `{slug}` is occupied by a non-system role in tenant {tenant_id}"
    )]
    BuiltInRoleSlugCollision { tenant_id: Uuid, slug: String },
}

/// Database-backed writer for built-in role assignment and reconciliation.
///
/// Routine role assignment and role-definition reconciliation are deliberately
/// separate. Assigning a user to an existing role must not silently change the
/// permissions of every other user carrying that role.
pub struct RbacRoleAssignmentDbWriter {
    db: DatabaseConnection,
}

impl RbacRoleAssignmentDbWriter {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// Assign and fully reconcile a built-in role atomically.
    ///
    /// This is intended for bootstrap and installer workflows. Runtime user
    /// administration should use `assign_role_on` inside its owning transaction.
    pub async fn assign_role_permissions(
        &self,
        tenant_id: Uuid,
        user_id: Uuid,
        role: UserRole,
    ) -> Result<(), RbacRoleAssignmentError> {
        ensure_supported_backend(self.db.get_database_backend())?;
        let tx = self
            .db
            .begin()
            .await
            .map_err(|error| RbacRoleAssignmentError::Database(error.to_string()))?;
        let result = Self::assign_role_permissions_on(&tx, tenant_id, user_id, role).await;

        match result {
            Ok(()) => tx
                .commit()
                .await
                .map_err(|error| RbacRoleAssignmentError::Database(error.to_string())),
            Err(error) => {
                tx.rollback().await.map_err(|rollback_error| {
                    RbacRoleAssignmentError::Database(format!(
                        "role assignment failed: {error}; rollback failed: {rollback_error}"
                    ))
                })?;
                Err(error)
            }
        }
    }

    /// Assign and reconcile a built-in role inside the caller's transaction.
    ///
    /// Reconciliation may change the effective permissions of every user with
    /// this role. Hosts with live authorization caches must perform appropriate
    /// post-commit fan-out invalidation.
    pub async fn assign_role_permissions_on<C>(
        db: &C,
        tenant_id: Uuid,
        user_id: Uuid,
        role: UserRole,
    ) -> Result<(), RbacRoleAssignmentError>
    where
        C: ConnectionTrait,
    {
        if tenant_id.is_nil() {
            return Err(RbacRoleAssignmentError::Database(
                "tenant_id must not be nil".to_string(),
            ));
        }
        if user_id.is_nil() {
            return Err(RbacRoleAssignmentError::Database(
                "user_id must not be nil".to_string(),
            ));
        }
        tracing::debug!(
            tenant_id = %tenant_id,
            user_id = %user_id,
            role = %role,
            "Assigning role permissions on db"
        );
        ensure_supported_backend(db.get_database_backend())?;
        ConnectionRoleAssignmentWriter { db }
            .assign_role(tenant_id, user_id, role, true)
            .await
    }

    /// Assign a user to a built-in role inside the caller's transaction.
    ///
    /// Existing role definitions are not reconciled. A newly created role is
    /// initialized with its canonical permissions before the user link is added.
    pub async fn assign_role_on<C>(
        db: &C,
        tenant_id: Uuid,
        user_id: Uuid,
        role: UserRole,
    ) -> Result<(), RbacRoleAssignmentError>
    where
        C: ConnectionTrait,
    {
        if tenant_id.is_nil() {
            return Err(RbacRoleAssignmentError::Database(
                "tenant_id must not be nil".to_string(),
            ));
        }
        if user_id.is_nil() {
            return Err(RbacRoleAssignmentError::Database(
                "user_id must not be nil".to_string(),
            ));
        }
        tracing::debug!(
            tenant_id = %tenant_id,
            user_id = %user_id,
            role = %role,
            "Assigning role on db"
        );
        ensure_supported_backend(db.get_database_backend())?;
        ConnectionRoleAssignmentWriter { db }
            .assign_role(tenant_id, user_id, role, false)
            .await
    }

    /// Materialize a missing built-in role, without reconciling an existing one.
    /// The caller owns the transaction and authorization decision.
    pub async fn ensure_builtin_role_definition_on(
        db: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        role: &UserRole,
    ) -> Result<(), RbacRoleAssignmentError> {
        ensure_supported_backend(db.get_database_backend())?;
        let writer = ConnectionRoleAssignmentWriter { db };
        let ensured = writer.ensure_role(tenant_id, role).await?;
        if ensured.created {
            writer
                .reconcile_role_permissions(ensured.id, tenant_id, role)
                .await?;
        }
        Ok(())
    }

    /// Replace memberships after the caller has obtained an owner mutation plan.
    /// The caller must retain the user/role fences and roll back on error.
    /// Host commit and post-commit invalidation remain outside this operation.
    pub async fn replace_role_on<C>(
        db: &C,
        tenant_id: Uuid,
        user_id: Uuid,
        role: UserRole,
    ) -> Result<(), RbacRoleAssignmentError>
    where
        C: ConnectionTrait,
    {
        if tenant_id.is_nil() {
            return Err(RbacRoleAssignmentError::Database(
                "tenant_id must not be nil".to_string(),
            ));
        }
        if user_id.is_nil() {
            return Err(RbacRoleAssignmentError::Database(
                "user_id must not be nil".to_string(),
            ));
        }
        tracing::debug!(
            tenant_id = %tenant_id,
            user_id = %user_id,
            role = %role,
            "Replacing role on db"
        );
        Self::remove_tenant_role_assignments_on(db, tenant_id, user_id).await?;
        Self::assign_role_on(db, tenant_id, user_id, role.clone()).await?;
        // A successful SQL statement is not proof of the requested effect:
        // a trigger can suppress deletion or insertion without a driver error.
        let exact = crate::has_exact_tenant_role_assignment_on(db, tenant_id, user_id, &role)
            .await
            .map_err(|error| match error {
                crate::RbacRolePersistenceError::Database(error) => {
                    RbacRoleAssignmentError::Statement(error)
                }
                other => RbacRoleAssignmentError::Database(other.to_string()),
            })?;
        if !exact {
            return Err(RbacRoleAssignmentError::MissingPersistedRecord(
                "exact tenant role assignment",
            ));
        }
        Ok(())
    }

    /// Remove the user's tenant role memberships inside the caller's transaction.
    ///
    /// The host owns commit and post-commit invalidation. The owner validates
    /// subject tenancy before changing any relation.
    pub async fn remove_tenant_role_assignments_on<C>(
        db: &C,
        tenant_id: Uuid,
        user_id: Uuid,
    ) -> Result<(), RbacRoleAssignmentError>
    where
        C: ConnectionTrait,
    {
        if tenant_id.is_nil() {
            return Err(RbacRoleAssignmentError::Database(
                "tenant_id must not be nil".to_string(),
            ));
        }
        if user_id.is_nil() {
            return Err(RbacRoleAssignmentError::Database(
                "user_id must not be nil".to_string(),
            ));
        }
        tracing::debug!(
            tenant_id = %tenant_id,
            user_id = %user_id,
            "Removing tenant role assignments on db"
        );
        let backend = db.get_database_backend();
        ensure_supported_backend(backend)?;
        ConnectionRoleAssignmentWriter { db }
            .ensure_user_tenant(tenant_id, user_id)
            .await?;
        let sql = match backend {
            DbBackend::Sqlite => {
                "DELETE FROM user_roles WHERE user_id = ?1 AND role_id IN (SELECT id FROM roles WHERE tenant_id = ?2)"
            }
            _ => {
                "DELETE FROM user_roles WHERE user_id = $1 AND role_id IN (SELECT id FROM roles WHERE tenant_id = $2)"
            }
        };
        db.execute_raw(Statement::from_sql_and_values(
            backend,
            sql,
            vec![user_id.into(), tenant_id.into()],
        ))
        .await
        .map_err(RbacRoleAssignmentError::Statement)?;
        Ok(())
    }
}

struct EnsuredRole {
    id: Uuid,
    created: bool,
}

pub(crate) async fn seed_digital_key_secret_grant(
    db: &impl ConnectionTrait,
) -> Result<(), RbacRoleAssignmentError> {
    let backend = db.get_database_backend();
    ensure_supported_backend(backend)?;
    if backend == DbBackend::Postgres {
        // The maintenance migration must fail if its connection can see only some tenants.
        db.execute_unprepared("SET LOCAL row_security = off")
            .await
            .map_err(RbacRoleAssignmentError::Statement)?;
        db.execute_unprepared(
            "LOCK TABLE roles, permissions, role_permissions IN SHARE ROW EXCLUSIVE MODE NOWAIT",
        )
        .await
        .map_err(RbacRoleAssignmentError::Statement)?;
    } else {
        db.execute_unprepared("UPDATE roles SET id = id WHERE 1 = 0")
            .await
            .map_err(RbacRoleAssignmentError::Statement)?;
    }

    let roles = db.query_all_raw(Statement::from_string(backend,
        "SELECT id, tenant_id FROM roles WHERE slug = 'super_admin' AND is_system = TRUE ORDER BY tenant_id, id",
    )).await.map_err(RbacRoleAssignmentError::Statement)?;
    let writer = ConnectionRoleAssignmentWriter { db };
    for role in roles {
        let role_id = role
            .try_get("", "id")
            .map_err(RbacRoleAssignmentError::Statement)?;
        let tenant_id = role
            .try_get("", "tenant_id")
            .map_err(RbacRoleAssignmentError::Statement)?;
        let permission_id = writer
            .ensure_permission(tenant_id, &Permission::DIGITAL_KEY_SECRETS_MANAGE)
            .await?;
        writer
            .ensure_role_permission(role_id, permission_id)
            .await?;
        if !writer
            .load_role_permission_ids(role_id)
            .await?
            .contains(&permission_id)
        {
            return Err(RbacRoleAssignmentError::MissingPersistedRecord(
                "digital key secret grant",
            ));
        }
    }
    Ok(())
}

struct ConnectionRoleAssignmentWriter<'a, C>
where
    C: ConnectionTrait,
{
    db: &'a C,
}

impl<C> ConnectionRoleAssignmentWriter<'_, C>
where
    C: ConnectionTrait,
{
    async fn assign_role(
        &self,
        tenant_id: Uuid,
        user_id: Uuid,
        role: UserRole,
        reconcile_existing_role: bool,
    ) -> Result<(), RbacRoleAssignmentError> {
        self.ensure_user_tenant(tenant_id, user_id).await?;
        let ensured_role = self.ensure_role(tenant_id, &role).await?;
        // The role must precede shared permission keys. A caller may already
        // own a wider ordered role set, so never wait on a late role fence.
        self.lock_assignment_role(tenant_id, &role, ensured_role.id)
            .await?;

        if reconcile_existing_role || ensured_role.created {
            self.reconcile_role_permissions(ensured_role.id, tenant_id, &role)
                .await?;
        }
        self.ensure_user_role(user_id, ensured_role.id).await?;

        Ok(())
    }

    async fn reconcile_role_permissions(
        &self,
        role_id: Uuid,
        tenant_id: Uuid,
        role: &UserRole,
    ) -> Result<(), RbacRoleAssignmentError> {
        if self.db.get_database_backend() == DbBackend::Postgres {
            // Reserve all modes needed for reconciliation before the first
            // vocabulary lookup or grant write, including the role revision.
            self.db
                .execute_unprepared(
                    "LOCK TABLE roles, permissions, role_permissions IN ROW EXCLUSIVE MODE NOWAIT",
                )
                .await
                .map_err(RbacRoleAssignmentError::Statement)?;
        }
        let mut expected_permission_ids = HashSet::new();
        // The permission vocabulary's unique key is shared across roles.
        // Use the same (resource, action) order as control-plane grant writes.
        let defaults = Rbac::permissions_for_role(role);
        let mut ordered = defaults.iter().collect::<Vec<_>>();
        ordered.sort_by_cached_key(|permission| {
            (
                permission.resource.to_string(),
                permission.action.to_string(),
            )
        });
        for permission in ordered {
            let permission_id = self.ensure_permission(tenant_id, permission).await?;
            self.ensure_role_permission(role_id, permission_id).await?;
            expected_permission_ids.insert(permission_id);
        }
        self.remove_stale_role_permissions(role_id, &expected_permission_ids)
            .await?;
        // Conflict-do-nothing is legitimate for an existing link, but a
        // suppressed insert/delete must not acknowledge an incomplete seed.
        let persisted = self.load_role_permission_ids(role_id).await?;
        if persisted.len() != expected_permission_ids.len()
            || persisted.into_iter().collect::<HashSet<_>>() != expected_permission_ids
        {
            return Err(RbacRoleAssignmentError::MissingPersistedRecord(
                "exact role permission set",
            ));
        }
        Ok(())
    }

    async fn ensure_user_tenant(
        &self,
        expected_tenant_id: Uuid,
        user_id: Uuid,
    ) -> Result<(), RbacRoleAssignmentError> {
        let backend = self.db.get_database_backend();
        let sql = match backend {
            DbBackend::Sqlite => "SELECT tenant_id FROM users WHERE id = ?1 LIMIT 1",
            _ => "SELECT tenant_id FROM users WHERE id = $1 LIMIT 1 FOR UPDATE",
        };
        let actual_tenant_id = self
            .query_uuid(sql, "tenant_id", vec![user_id.into()])
            .await?
            .ok_or(RbacRoleAssignmentError::MissingPersistedRecord("user"))?;

        if actual_tenant_id != expected_tenant_id {
            return Err(RbacRoleAssignmentError::UserTenantMismatch {
                user_id,
                expected_tenant_id,
                actual_tenant_id,
            });
        }

        Ok(())
    }

    async fn lock_assignment_role(
        &self,
        tenant_id: Uuid,
        role: &UserRole,
        role_id: Uuid,
    ) -> Result<(), RbacRoleAssignmentError> {
        if self.db.get_database_backend() == DbBackend::Postgres {
            self.db
                .execute_unprepared("LOCK TABLE roles IN ROW SHARE MODE NOWAIT")
                .await
                .map_err(RbacRoleAssignmentError::Statement)?;
            let slug = role.to_string();
            let locked = self.query_id(
                "SELECT id FROM roles WHERE tenant_id = $1 AND slug = $2 AND id = $3 AND is_system = TRUE FOR UPDATE NOWAIT",
                vec![tenant_id.into(), slug.into(), role_id.into()],
            ).await?;
            if locked != Some(role_id) {
                return Err(RbacRoleAssignmentError::MissingPersistedRecord("role"));
            }
        }
        Ok(())
    }

    async fn ensure_role(
        &self,
        tenant_id: Uuid,
        role: &UserRole,
    ) -> Result<EnsuredRole, RbacRoleAssignmentError> {
        if self.db.get_database_backend() == DbBackend::Postgres {
            self.db
                .execute_unprepared("LOCK TABLE roles IN ROW SHARE MODE NOWAIT")
                .await
                .map_err(RbacRoleAssignmentError::Statement)?;
        }
        let slug = role.to_string();
        if let Some((id, is_system)) = self.find_role(tenant_id, &slug).await? {
            return Ok(EnsuredRole {
                id: validate_builtin_role(tenant_id, &slug, id, is_system)?,
                created: false,
            });
        }

        if self.db.get_database_backend() == DbBackend::Postgres {
            self.db
                .execute_unprepared("LOCK TABLE roles IN ROW EXCLUSIVE MODE NOWAIT")
                .await
                .map_err(RbacRoleAssignmentError::Statement)?;
            self.fence_tenant_parent(tenant_id).await?;
        }
        let proposed_id = rustok_core::generate_id();
        let insert = self.execute(
            "INSERT INTO roles (id, tenant_id, name, slug, description, is_system) VALUES ({id}, {tenant}, {name}, {slug}, NULL, TRUE) ON CONFLICT (tenant_id, slug) DO NOTHING",
            vec![
                proposed_id.into(),
                tenant_id.into(),
                slug.clone().into(),
                slug.clone().into(),
            ],
        ).await;
        if let Err(error) = insert {
            // SQLite aborts a conflicting natural-key statement before
            // REPLACE can delete the current role. Re-read the winner in the
            // still-usable transaction; unrelated failures remain failures.
            if let Some((id, is_system)) = self.find_role(tenant_id, &slug).await? {
                return Ok(EnsuredRole {
                    id: validate_builtin_role(tenant_id, &slug, id, is_system)?,
                    created: false,
                });
            }
            return Err(error);
        }

        let (id, is_system) = self
            .find_role(tenant_id, &slug)
            .await?
            .ok_or(RbacRoleAssignmentError::MissingPersistedRecord("role"))?;
        Ok(EnsuredRole {
            id: validate_builtin_role(tenant_id, &slug, id, is_system)?,
            // A concurrent initializer may have won the unique slug insert.
            // Never reconcile that existing role as though we created it.
            created: id == proposed_id,
        })
    }

    async fn find_role(
        &self,
        tenant_id: Uuid,
        slug: &str,
    ) -> Result<Option<(Uuid, bool)>, RbacRoleAssignmentError> {
        let backend = self.db.get_database_backend();
        let sql = match backend {
            DbBackend::Sqlite => {
                "SELECT id, is_system FROM roles WHERE tenant_id = ?1 AND slug = ?2 LIMIT 1"
            }
            _ => "SELECT id, is_system FROM roles WHERE tenant_id = $1 AND slug = $2 LIMIT 1",
        };
        self.db
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                sql,
                vec![tenant_id.into(), slug.into()],
            ))
            .await
            .map_err(RbacRoleAssignmentError::Statement)?
            .map(|row| {
                let id = row
                    .try_get("", "id")
                    .map_err(RbacRoleAssignmentError::Statement)?;
                let is_system = row
                    .try_get("", "is_system")
                    .map_err(RbacRoleAssignmentError::Statement)?;
                Ok((id, is_system))
            })
            .transpose()
    }

    async fn fence_tenant_parent(&self, tenant_id: Uuid) -> Result<(), RbacRoleAssignmentError> {
        self.db
            .execute_unprepared("LOCK TABLE tenants IN ROW SHARE MODE NOWAIT")
            .await
            .map_err(RbacRoleAssignmentError::Statement)?;
        self.query_id(
            "SELECT id FROM tenants WHERE id = $1 FOR KEY SHARE NOWAIT",
            vec![tenant_id.into()],
        )
        .await?
        .ok_or(RbacRoleAssignmentError::MissingPersistedRecord("tenant"))?;
        Ok(())
    }

    async fn ensure_permission(
        &self,
        tenant_id: Uuid,
        permission: &Permission,
    ) -> Result<Uuid, RbacRoleAssignmentError> {
        let resource = permission.resource.to_string();
        let action = permission.action.to_string();
        let backend = self.db.get_database_backend();
        let select = match backend {
            DbBackend::Sqlite => {
                "SELECT id FROM permissions WHERE tenant_id = ?1 AND resource = ?2 AND action = ?3 LIMIT 1"
            }
            _ => {
                "SELECT id FROM permissions WHERE tenant_id = $1 AND resource = $2 AND action = $3 LIMIT 1"
            }
        };
        if let Some(id) = self
            .query_id(
                select,
                vec![
                    tenant_id.into(),
                    resource.clone().into(),
                    action.clone().into(),
                ],
            )
            .await?
        {
            return Ok(id);
        }

        if backend == DbBackend::Postgres {
            self.fence_tenant_parent(tenant_id).await?;
        }
        let insert = self.execute(
            "INSERT INTO permissions (id, tenant_id, resource, action, description) VALUES ({id}, {tenant}, {resource}, {action}, NULL) ON CONFLICT (tenant_id, resource, action) DO NOTHING",
            vec![
                rustok_core::generate_id().into(),
                tenant_id.into(),
                resource.clone().into(),
                action.clone().into(),
            ],
        ).await;
        if let Err(error) = insert {
            // SQLite's ABORT guard prevents hidden parent replacement. A
            // canonical concurrent winner is still reusable after readback.
            if let Some(id) = self
                .query_id(
                    select,
                    vec![
                        tenant_id.into(),
                        resource.clone().into(),
                        action.clone().into(),
                    ],
                )
                .await?
            {
                return Ok(id);
            }
            return Err(error);
        }

        self.query_id(
            select,
            vec![tenant_id.into(), resource.into(), action.into()],
        )
        .await?
        .ok_or(RbacRoleAssignmentError::MissingPersistedRecord(
            "permission",
        ))
    }

    async fn ensure_user_role(
        &self,
        user_id: Uuid,
        role_id: Uuid,
    ) -> Result<(), RbacRoleAssignmentError> {
        self.execute(
            "INSERT INTO user_roles (id, user_id, role_id) VALUES ({id}, {user}, {role}) ON CONFLICT (user_id, role_id) DO NOTHING",
            vec![rustok_core::generate_id().into(), user_id.into(), role_id.into()],
        )
        .await?;
        // Accept an existing membership but never an ignored insert that
        // left the subject without the requested role.
        let sql = match self.db.get_database_backend() {
            DbBackend::Sqlite => "SELECT id FROM user_roles WHERE user_id = ?1 AND role_id = ?2",
            _ => "SELECT id FROM user_roles WHERE user_id = $1 AND role_id = $2",
        };
        self.query_id(sql, vec![user_id.into(), role_id.into()])
            .await?
            .ok_or(RbacRoleAssignmentError::MissingPersistedRecord(
                "user role assignment",
            ))?;
        Ok(())
    }

    async fn ensure_role_permission(
        &self,
        role_id: Uuid,
        permission_id: Uuid,
    ) -> Result<(), RbacRoleAssignmentError> {
        self.execute(
            "INSERT INTO role_permissions (id, role_id, permission_id) VALUES ({id}, {relation_role}, {permission}) ON CONFLICT (role_id, permission_id) DO NOTHING",
            vec![
                rustok_core::generate_id().into(),
                role_id.into(),
                permission_id.into(),
            ],
        )
        .await
    }

    async fn remove_stale_role_permissions(
        &self,
        role_id: Uuid,
        expected_permission_ids: &HashSet<Uuid>,
    ) -> Result<(), RbacRoleAssignmentError> {
        let existing_permission_ids = self.load_role_permission_ids(role_id).await?;
        for permission_id in
            stale_role_permission_ids(existing_permission_ids, expected_permission_ids)
        {
            self.delete_role_permission(role_id, permission_id).await?;
        }
        Ok(())
    }

    async fn load_role_permission_ids(
        &self,
        role_id: Uuid,
    ) -> Result<Vec<Uuid>, RbacRoleAssignmentError> {
        let backend = self.db.get_database_backend();
        let sql = match backend {
            DbBackend::Sqlite => "SELECT permission_id FROM role_permissions WHERE role_id = ?1",
            _ => "SELECT permission_id FROM role_permissions WHERE role_id = $1",
        };
        let rows = self
            .db
            .query_all_raw(Statement::from_sql_and_values(
                backend,
                sql,
                vec![role_id.into()],
            ))
            .await
            .map_err(RbacRoleAssignmentError::Statement)?;

        rows.into_iter()
            .map(|row| {
                row.try_get("", "permission_id")
                    .map_err(RbacRoleAssignmentError::Statement)
            })
            .collect()
    }

    async fn delete_role_permission(
        &self,
        role_id: Uuid,
        permission_id: Uuid,
    ) -> Result<(), RbacRoleAssignmentError> {
        let backend = self.db.get_database_backend();
        let sql = match backend {
            DbBackend::Sqlite => {
                "DELETE FROM role_permissions WHERE role_id = ?1 AND permission_id = ?2"
            }
            _ => "DELETE FROM role_permissions WHERE role_id = $1 AND permission_id = $2",
        };
        self.db
            .execute_raw(Statement::from_sql_and_values(
                backend,
                sql,
                vec![role_id.into(), permission_id.into()],
            ))
            .await
            .map_err(RbacRoleAssignmentError::Statement)?;
        Ok(())
    }

    async fn execute(
        &self,
        template: &str,
        values: Vec<sea_orm::Value>,
    ) -> Result<(), RbacRoleAssignmentError> {
        let backend = self.db.get_database_backend();
        let sql = render_insert_sql(template, backend);
        self.db
            .execute_raw(Statement::from_sql_and_values(backend, sql, values))
            .await
            .map_err(RbacRoleAssignmentError::Statement)?;
        Ok(())
    }

    async fn query_id(
        &self,
        sql: &str,
        values: Vec<sea_orm::Value>,
    ) -> Result<Option<Uuid>, RbacRoleAssignmentError> {
        self.query_uuid(sql, "id", values).await
    }

    async fn query_uuid(
        &self,
        sql: &str,
        column: &str,
        values: Vec<sea_orm::Value>,
    ) -> Result<Option<Uuid>, RbacRoleAssignmentError> {
        self.db
            .query_one_raw(Statement::from_sql_and_values(
                self.db.get_database_backend(),
                sql,
                values,
            ))
            .await
            .map_err(RbacRoleAssignmentError::Statement)?
            .map(|row| {
                row.try_get("", column)
                    .map_err(RbacRoleAssignmentError::Statement)
            })
            .transpose()
    }
}

fn validate_builtin_role(
    tenant_id: Uuid,
    slug: &str,
    role_id: Uuid,
    is_system: bool,
) -> Result<Uuid, RbacRoleAssignmentError> {
    if is_system {
        Ok(role_id)
    } else {
        Err(RbacRoleAssignmentError::BuiltInRoleSlugCollision {
            tenant_id,
            slug: slug.to_string(),
        })
    }
}

fn ensure_supported_backend(backend: DbBackend) -> Result<(), RbacRoleAssignmentError> {
    match backend {
        DbBackend::Postgres | DbBackend::Sqlite => Ok(()),
        DbBackend::MySql | _ => Err(RbacRoleAssignmentError::UnsupportedBackend("unsupported")),
    }
}

fn stale_role_permission_ids(
    existing_permission_ids: Vec<Uuid>,
    expected_permission_ids: &HashSet<Uuid>,
) -> Vec<Uuid> {
    existing_permission_ids
        .into_iter()
        .filter(|permission_id| !expected_permission_ids.contains(permission_id))
        .collect()
}

fn render_insert_sql(template: &str, backend: DbBackend) -> String {
    let markers = match backend {
        DbBackend::Sqlite => ["?1", "?2", "?3", "?4"],
        _ => ["$1", "$2", "$3", "$4"],
    };
    template
        .replace("{id}", markers[0])
        .replace("{tenant}", markers[1])
        .replace("{name}", markers[2])
        .replace("{slug}", markers[3])
        .replace("{resource}", markers[2])
        .replace("{action}", markers[3])
        .replace("{user}", markers[1])
        .replace("{relation_role}", markers[1])
        .replace("{role}", markers[2])
        .replace("{permission}", markers[2])
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{
        ConnectionRoleAssignmentWriter, RbacRoleAssignmentDbWriter, ensure_supported_backend,
        render_insert_sql, stale_role_permission_ids, validate_builtin_role,
    };
    use rustok_core::UserRole;
    use sea_orm::{ConnectionTrait, DbBackend, Statement};
    use uuid::Uuid;

    const ROLE_PERMISSION_INSERT: &str = "INSERT INTO role_permissions (id, role_id, permission_id) VALUES ({id}, {relation_role}, {permission}) ON CONFLICT (role_id, permission_id) DO NOTHING";
    const USER_ROLE_INSERT: &str = "INSERT INTO user_roles (id, user_id, role_id) VALUES ({id}, {user}, {role}) ON CONFLICT (user_id, role_id) DO NOTHING";

    #[test]
    fn postgres_role_permission_markers_bind_distinct_ids() {
        let rendered = render_insert_sql(ROLE_PERMISSION_INSERT, DbBackend::Postgres);

        assert!(rendered.contains("VALUES ($1, $2, $3)"));
        assert!(!rendered.contains("VALUES ($1, $3, $3)"));
    }

    #[test]
    fn sqlite_role_permission_markers_bind_distinct_ids() {
        let rendered = render_insert_sql(ROLE_PERMISSION_INSERT, DbBackend::Sqlite);

        assert!(rendered.contains("VALUES (?1, ?2, ?3)"));
        assert!(!rendered.contains("VALUES (?1, ?3, ?3)"));
    }

    #[test]
    fn user_role_markers_keep_user_and_role_positions() {
        assert!(
            render_insert_sql(USER_ROLE_INSERT, DbBackend::Postgres)
                .contains("VALUES ($1, $2, $3)")
        );
        assert!(
            render_insert_sql(USER_ROLE_INSERT, DbBackend::Sqlite).contains("VALUES (?1, ?2, ?3)")
        );
    }

    #[test]
    fn stale_permission_detection_removes_only_unexpected_links() {
        let retained = Uuid::new_v4();
        let stale = Uuid::new_v4();
        let expected = HashSet::from([retained]);

        assert_eq!(
            stale_role_permission_ids(vec![retained, stale], &expected),
            vec![stale]
        );
    }

    #[test]
    fn unsupported_mysql_backend_is_rejected_before_writes() {
        assert!(ensure_supported_backend(DbBackend::Postgres).is_ok());
        assert!(ensure_supported_backend(DbBackend::Sqlite).is_ok());
        assert!(ensure_supported_backend(DbBackend::MySql).is_err());
    }

    #[test]
    fn non_system_role_cannot_occupy_builtin_slug() {
        let tenant_id = Uuid::new_v4();
        let role_id = Uuid::new_v4();

        assert!(validate_builtin_role(tenant_id, "admin", role_id, true).is_ok());
        assert!(validate_builtin_role(tenant_id, "admin", role_id, false).is_err());
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_RBAC_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn late_assignment_role_fence_preserves_driver_conflict() {
        use super::*;
        use rustok_core::resilience::retry::{
            PostgresTransactionConflict, rollback_for_transaction_retry,
        };

        let db =
            sea_orm::Database::connect(std::env::var("RUSTOK_RBAC_TEST_DATABASE_URL").unwrap())
                .await
                .unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let schema = format!("rbac_assignment_retry_{}", Uuid::new_v4().simple());
        let tenant = Uuid::new_v4();
        let role = Uuid::new_v4();
        db.execute_unprepared(&format!(
            "CREATE SCHEMA {schema};
             CREATE TABLE {schema}.roles (id UUID PRIMARY KEY, tenant_id UUID NOT NULL,
                 slug TEXT NOT NULL, is_system BOOLEAN NOT NULL);
             INSERT INTO {schema}.roles VALUES ('{role}', '{tenant}', 'admin', TRUE)"
        ))
        .await
        .unwrap();

        let holder = db.begin().await.unwrap();
        holder
            .execute_unprepared(&format!("SELECT id FROM {schema}.roles FOR UPDATE"))
            .await
            .unwrap();
        let contender = db.begin().await.unwrap();
        contender
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        let writer = ConnectionRoleAssignmentWriter { db: &contender };
        let error = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            writer.lock_assignment_role(tenant, &UserRole::Admin, role),
        )
        .await
        .expect("late assignment fence must not wait")
        .unwrap_err();
        let RbacRoleAssignmentError::Statement(error) = error else {
            panic!("driver failure must retain its original type");
        };
        assert_eq!(
            PostgresTransactionConflict::classify(DbBackend::Postgres, &error),
            Some(PostgresTransactionConflict::LockUnavailable)
        );
        assert!(
            rollback_for_transaction_retry(contender, &error, 1)
                .await
                .unwrap()
        );
        holder.rollback().await.unwrap();

        let retry = db.begin().await.unwrap();
        retry
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        ConnectionRoleAssignmentWriter { db: &retry }
            .lock_assignment_role(tenant, &UserRole::Admin, role)
            .await
            .unwrap();
        retry.rollback().await.unwrap();

        // FOR UPDATE NOWAIT does not prevent an implicit relation-lock
        // wait. Reject ACCESS EXCLUSIVE before attempting the row query.
        let holder = db.begin().await.unwrap();
        holder
            .execute_unprepared(&format!(
                "LOCK TABLE {schema}.roles IN ACCESS EXCLUSIVE MODE"
            ))
            .await
            .unwrap();
        let contender = db.begin().await.unwrap();
        contender
            .execute_unprepared(&format!(
                "SET LOCAL search_path TO {schema}; SET LOCAL lock_timeout = '8s'"
            ))
            .await
            .unwrap();
        let writer = ConnectionRoleAssignmentWriter { db: &contender };
        let error = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            writer.lock_assignment_role(tenant, &UserRole::Admin, role),
        )
        .await
        .expect("late assignment table fence must not wait")
        .unwrap_err();
        let RbacRoleAssignmentError::Statement(error) = error else {
            panic!("driver failure must retain its original type");
        };
        assert_eq!(
            PostgresTransactionConflict::classify(DbBackend::Postgres, &error),
            Some(PostgresTransactionConflict::LockUnavailable)
        );
        contender.rollback().await.unwrap();
        holder.rollback().await.unwrap();

        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn bootstrap_rejects_suppressed_membership_and_grant_effects() {
        use super::*;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let tenant = Uuid::new_v4();
        let user = Uuid::new_v4();
        db.execute_unprepared(&format!(
            "CREATE TABLE users (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL);
             CREATE TABLE roles (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, name TEXT, slug TEXT, description TEXT, is_system BOOLEAN, UNIQUE (tenant_id, slug));
             CREATE TABLE permissions (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, resource TEXT, action TEXT, description TEXT, UNIQUE (tenant_id, resource, action));
             CREATE TABLE user_roles (id BLOB PRIMARY KEY, user_id BLOB NOT NULL, role_id BLOB NOT NULL, UNIQUE (user_id, role_id));
             CREATE TABLE role_permissions (id BLOB PRIMARY KEY, role_id BLOB NOT NULL, permission_id BLOB NOT NULL, UNIQUE (role_id, permission_id));
             INSERT INTO users VALUES (X'{user}', X'{tenant}');",
            user = user.simple(), tenant = tenant.simple(),
        )).await.unwrap();
        for (table, missing) in [
            ("user_roles", "user role assignment"),
            ("role_permissions", "exact role permission set"),
        ] {
            let tx = db.begin().await.unwrap();
            tx.execute_unprepared(&format!(
                "CREATE TRIGGER suppress_insert BEFORE INSERT ON {table} BEGIN SELECT RAISE(IGNORE); END;"
            )).await.unwrap();
            assert!(matches!(
                RbacRoleAssignmentDbWriter::assign_role_on(&tx, tenant, user, UserRole::Manager).await,
                Err(RbacRoleAssignmentError::MissingPersistedRecord(record)) if record == missing
            ));
            tx.rollback().await.unwrap();
            assert!(
                ConnectionRoleAssignmentWriter { db: &db }
                    .find_role(tenant, "manager")
                    .await
                    .unwrap()
                    .is_none()
            );
        }

        let tx = db.begin().await.unwrap();
        for _ in 0..2 {
            RbacRoleAssignmentDbWriter::assign_role_on(&tx, tenant, user, UserRole::Manager)
                .await
                .unwrap();
        }
        tx.commit().await.unwrap();

        let tx = db.begin().await.unwrap();
        let stale_id = Uuid::new_v4();
        let link_id = Uuid::new_v4();
        tx.execute_unprepared(&format!(
            "INSERT INTO permissions VALUES (X'{stale}', X'{tenant}', 'unknown', 'manage', NULL);
             INSERT INTO role_permissions SELECT X'{link}', id, X'{stale}' FROM roles WHERE slug = 'manager';
             CREATE TRIGGER suppress_delete BEFORE DELETE ON role_permissions BEGIN SELECT RAISE(IGNORE); END;",
            stale = stale_id.simple(), tenant = tenant.simple(), link = link_id.simple(),
        )).await.unwrap();
        assert!(matches!(
            RbacRoleAssignmentDbWriter::assign_role_permissions_on(
                &tx,
                tenant,
                user,
                UserRole::Manager
            )
            .await,
            Err(RbacRoleAssignmentError::MissingPersistedRecord(
                "exact role permission set"
            ))
        ));
        tx.rollback().await.unwrap();
    }

    #[tokio::test]
    async fn bootstrap_reuses_role_and_permission_winners_after_sqlite_parent_conflict() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let tenant = Uuid::new_v4();
        let user = Uuid::new_v4();
        let role_winner = Uuid::new_v4();
        db.execute_unprepared(&format!(
            "PRAGMA foreign_keys = ON;
             PRAGMA recursive_triggers = OFF;
             CREATE TABLE users (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL);
             CREATE TABLE roles (
                 id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, name TEXT,
                 slug TEXT, description TEXT, is_system BOOLEAN,
                 UNIQUE (tenant_id, slug)
             );
             CREATE TABLE permissions (
                 id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, resource TEXT,
                 action TEXT, description TEXT,
                 UNIQUE (tenant_id, resource, action)
             );
             CREATE TABLE user_roles (
                 id BLOB PRIMARY KEY, user_id BLOB NOT NULL, role_id BLOB NOT NULL,
                 UNIQUE (user_id, role_id)
             );
             CREATE TABLE role_permissions (
                 id BLOB PRIMARY KEY, role_id BLOB NOT NULL, permission_id BLOB NOT NULL,
                 UNIQUE (role_id, permission_id)
             );
             INSERT INTO users VALUES (X'{user}', X'{tenant}');",
            user = user.simple(),
            tenant = tenant.simple(),
        ))
        .await
        .unwrap();

        // Simulate a competing writer winning the natural key between the
        // owner's initial lookup and INSERT. FAIL preserves the winner row
        // while aborting the losing statement; the owner must read it back.
        db.execute_unprepared(&format!(
            "CREATE TRIGGER simulate_role_winner
             BEFORE INSERT ON roles WHEN NEW.slug = 'manager'
             BEGIN
                 INSERT INTO roles (id, tenant_id, name, slug, description, is_system)
                 VALUES (X'{role_winner}', NEW.tenant_id, NEW.name, NEW.slug,
                         NEW.description, NEW.is_system);
                 SELECT RAISE(FAIL, 'simulated concurrent role winner');
             END;
             CREATE TRIGGER simulate_permission_winner
             BEFORE INSERT ON permissions
             BEGIN
                 INSERT INTO permissions (id, tenant_id, resource, action, description)
                 VALUES (randomblob(16), NEW.tenant_id, NEW.resource, NEW.action, NEW.description);
                 SELECT RAISE(FAIL, 'simulated concurrent permission winner');
             END;"
        ))
        .await
        .unwrap();

        RbacRoleAssignmentDbWriter::new(db.clone())
            .assign_role_permissions(tenant, user, UserRole::Manager)
            .await
            .unwrap();

        let (persisted_role, is_system) = ConnectionRoleAssignmentWriter { db: &db }
            .find_role(tenant, "manager")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(persisted_role, role_winner);
        assert!(is_system);

        let memberships: i64 = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "SELECT COUNT(*) AS count FROM user_roles WHERE user_id = ?1",
                vec![user.into()],
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "count")
            .unwrap();
        let permissions: i64 = db
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT COUNT(*) AS count FROM permissions".to_string(),
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "count")
            .unwrap();
        let grants: i64 = db
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT COUNT(*) AS count FROM role_permissions".to_string(),
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "count")
            .unwrap();

        assert_eq!(memberships, 1);
        assert!(permissions > 0);
        assert_eq!(grants, permissions);
    }

    #[tokio::test]
    async fn assign_role_rejects_nil_tenant_or_user() {
        use super::*;
        use rustok_core::UserRole;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let nil_id = Uuid::nil();
        let valid_id = Uuid::new_v4();

        let err = RbacRoleAssignmentDbWriter::assign_role_permissions_on(
            &db,
            nil_id,
            valid_id,
            UserRole::Admin,
        )
        .await;
        assert!(
            matches!(err, Err(RbacRoleAssignmentError::Database(msg)) if msg.contains("tenant_id must not be nil"))
        );

        let err = RbacRoleAssignmentDbWriter::assign_role_permissions_on(
            &db,
            valid_id,
            nil_id,
            UserRole::Admin,
        )
        .await;
        assert!(
            matches!(err, Err(RbacRoleAssignmentError::Database(msg)) if msg.contains("user_id must not be nil"))
        );
    }
}
