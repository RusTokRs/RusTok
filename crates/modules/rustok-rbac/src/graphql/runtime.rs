use async_trait::async_trait;
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum RbacGraphqlRoleWriteError {
    #[error("permission denied: {0}")]
    Forbidden(String),
    #[error("role assignment target not found: {0}")]
    NotFound(String),
    #[error("role assignment conflict: {0}")]
    Conflict(String),
    #[error("role assignment failed: {0}")]
    /// Server-side diagnostic. The public GraphQL adapter must redact it.
    Internal(String),
}

#[derive(async_graphql::SimpleObject)]
pub struct RbacAssignableRole {
    pub id: Uuid,
    pub slug: String,
    pub display_name: String,
}

#[async_trait]
pub trait RbacGraphqlRoleWriter: Send + Sync {
    /// Advisory choices for the same user administration owner as assignment.
    async fn list_assignable_roles(
        &self,
        _tenant_id: Uuid,
        _actor_id: Uuid,
        _user_id: Uuid,
        _locale: String,
    ) -> Result<Vec<RbacAssignableRole>, RbacGraphqlRoleWriteError> {
        Err(RbacGraphqlRoleWriteError::Internal(
            "RBAC host must implement assignment role choices".to_string(),
        ))
    }

    /// Read-only history in the same verified control-plane session.
    async fn list_role_assignment_history(
        &self,
        _tenant_id: Uuid,
        _actor_id: Uuid,
        _session_id: Uuid,
        _filters: crate::RoleAssignmentHistoryFilters,
        _after: Option<String>,
    ) -> Result<crate::RoleAssignmentHistoryPage, RbacGraphqlRoleWriteError> {
        Err(RbacGraphqlRoleWriteError::Internal(
            "RBAC role history is unavailable".into(),
        ))
    }

    /// Assign the exact tenant role selected by the caller. Implementations
    /// must check UUID and slug in the same transaction that writes membership.
    async fn assign_user_role(
        &self,
        _tenant_id: &Uuid,
        _actor_id: &Uuid,
        _user_id: &Uuid,
        _role_id: Uuid,
        _role_slug: &str,
    ) -> Result<(), RbacGraphqlRoleWriteError> {
        Err(RbacGraphqlRoleWriteError::Internal(
            "RBAC host must implement identity-bound role assignment".to_string(),
        ))
    }

    /// Hosts without a local authorization cache must explicitly override this
    /// with Ok(()). Missing invalidation wiring is not a safe no-op.
    async fn invalidate_role_users(
        &self,
        _tenant_id: &Uuid,
        _role_id: &Uuid,
    ) -> Result<(), RbacGraphqlRoleWriteError> {
        Err(RbacGraphqlRoleWriteError::Internal(
            "RBAC host must explicitly implement local role-user invalidation".to_string(),
        ))
    }

    /// Expire local authorization after an unconfirmed grant-changing commit.
    /// No generation is confirmed: implementations must not publish or
    /// acknowledge a durable invalidation marker. Hosts with a namespace cache
    /// should clear it rather than rely on a fallible membership lookup.
    async fn role_permissions_commit_unconfirmed(
        &self,
        tenant_id: &Uuid,
        role_id: &Uuid,
    ) -> Result<(), RbacGraphqlRoleWriteError> {
        self.invalidate_role_users(tenant_id, role_id).await
    }

    /// Notify the host after a role-grant replacement and its durable generation commit.
    ///
    /// The generation is a global recovery watermark, not a per-role event.
    /// Hosts must explicitly reconcile or publish it. The default first expires
    /// local users, then reports missing committed-generation handling.
    async fn role_permissions_committed(
        &self,
        tenant_id: &Uuid,
        role_id: &Uuid,
        _generation: u64,
    ) -> Result<(), RbacGraphqlRoleWriteError> {
        self.invalidate_role_users(tenant_id, role_id).await?;
        Err(RbacGraphqlRoleWriteError::Internal(
            "RBAC host must explicitly handle committed permission-generation fan-out".to_string(),
        ))
    }
}

#[derive(Clone)]
pub struct RbacGraphqlRoleWriterHandle(pub Arc<dyn RbacGraphqlRoleWriter>);

/// A composed host could not resolve the tenant's module policy or permission ownership.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
#[error("RBAC module policy is temporarily unavailable")]
pub struct RbacModuleAvailabilityError;

/// Host-provided snapshot of permission ownership and tenant module enablement.
/// An uncomposed host omits the provider. A registered provider must return
/// either a real tenant snapshot or an error, never a stand-in module state.
#[async_trait]
pub trait RbacModuleAvailabilityProvider: Send + Sync {
    async fn permission_availability(
        &self,
        tenant_id: &Uuid,
    ) -> Result<crate::PermissionAvailability, RbacModuleAvailabilityError>;
}

#[derive(Clone)]
pub struct RbacModuleAvailabilityHandle(pub Arc<dyn RbacModuleAvailabilityProvider>);

/// Host-authenticated transaction authority for RBAC control-plane writes.
/// Implementations acquire credential, module policy and ordered role fences
/// on the supplied owner transaction, not on another pool connection.
#[derive(Clone)]
pub struct RbacLockedMutationAuthority {
    pub permissions: Vec<rustok_api::Permission>,
    pub availability: Option<crate::PermissionAvailability>,
    pub deadline: chrono::DateTime<chrono::Utc>,
}

impl RbacLockedMutationAuthority {
    /// Restrict live authority to the original admitted effective grants.
    /// A manage grant covers concrete actions on its resource, not the reverse.
    pub fn restrict_to(&mut self, admitted: &[rustok_api::Permission]) {
        let live = &self.permissions;
        let mut common: Vec<_> = live
            .iter()
            .chain(admitted)
            .copied()
            .filter(|permission| {
                rustok_api::has_effective_permission(live, permission)
                    && rustok_api::has_effective_permission(admitted, permission)
            })
            .collect();
        common.sort_by_cached_key(ToString::to_string);
        common.dedup();
        self.permissions = common;
    }
}

/// The returned authority must be bounded by both the admitted request
/// and current effective grants, not merely satisfy each gate independently.
#[async_trait]
pub trait RbacMutationAuthority: Send + Sync {
    async fn prepare(&self) -> Result<(), RbacGraphqlRoleWriteError>;
    async fn lock(
        &self,
        tx: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Uuid,
        target_role_id: Option<Uuid>,
        required: &[rustok_api::Permission],
    ) -> Result<RbacLockedMutationAuthority, RbacGraphqlRoleWriteError>;
    /// Block concurrent delegated credential issuance before taking the
    /// usual control-plane identity and role locks. Only grant patches need it.
    async fn lock_role_grant_replacement_fence_on(
        &self,
        tx: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
    ) -> Result<(), RbacGraphqlRoleWriteError>;

    /// Retire delegated Auth credentials for the members of the locked role.
    /// Must run in the same transaction, before publishing its durable generation.
    async fn revoke_role_delegation_on(
        &self,
        tx: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        role_id: Uuid,
    ) -> Result<(), sea_orm::DbErr>;

    async fn ensure_deadline(
        &self,
        tx: &sea_orm::DatabaseTransaction,
        authority: &RbacLockedMutationAuthority,
    ) -> Result<(), RbacGraphqlRoleWriteError>;
}

#[derive(Clone)]
pub struct RbacMutationAuthorityHandle(pub Arc<dyn RbacMutationAuthority>);

#[cfg(test)]
mod tests {
    use super::{RbacGraphqlRoleWriteError, RbacGraphqlRoleWriter, RbacLockedMutationAuthority};
    use rustok_api::Permission;
    use uuid::Uuid;

    struct MissingInvalidationWriter;

    #[async_trait::async_trait]
    impl RbacGraphqlRoleWriter for MissingInvalidationWriter {}

    struct LocalOnlyInvalidationWriter;

    #[async_trait::async_trait]
    impl RbacGraphqlRoleWriter for LocalOnlyInvalidationWriter {
        async fn invalidate_role_users(
            &self,
            _tenant_id: &Uuid,
            _role_id: &Uuid,
        ) -> Result<(), RbacGraphqlRoleWriteError> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn missing_local_invalidation_handler_fails_closed() {
        let writer = MissingInvalidationWriter;
        let tenant = Uuid::new_v4();
        let role = Uuid::new_v4();

        assert!(writer.invalidate_role_users(&tenant, &role).await.is_err());
        assert!(
            writer
                .role_permissions_commit_unconfirmed(&tenant, &role)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn committed_generation_requires_explicit_host_acknowledgement() {
        let writer = LocalOnlyInvalidationWriter;
        assert!(
            writer
                .role_permissions_committed(&Uuid::new_v4(), &Uuid::new_v4(), 1)
                .await
                .is_err()
        );
    }

    #[test]
    fn locked_authority_intersects_effective_grants_without_expanding_manage() {
        for (live, admitted) in [
            (
                vec![Permission::USERS_MANAGE, Permission::SETTINGS_MANAGE],
                vec![Permission::USERS_READ, Permission::POSTS_MANAGE],
            ),
            (
                vec![Permission::USERS_READ, Permission::POSTS_MANAGE],
                vec![Permission::USERS_MANAGE, Permission::SETTINGS_MANAGE],
            ),
        ] {
            let mut authority = RbacLockedMutationAuthority {
                permissions: live,
                availability: None,
                deadline: chrono::Utc::now(),
            };
            authority.restrict_to(&admitted);
            assert_eq!(authority.permissions, vec![Permission::USERS_READ]);
            authority.restrict_to(&admitted);
            assert_eq!(authority.permissions, vec![Permission::USERS_READ]);
            authority.restrict_to(&[]);
            assert!(authority.permissions.is_empty());
        }
    }
}
