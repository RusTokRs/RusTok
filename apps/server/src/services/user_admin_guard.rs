use std::str::FromStr;
use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{Permission, has_effective_permission};
use rustok_auth::{
    AuthAdminMutationContext, AuthAdminMutationError, CreateUserCommand, IssueUserInviteCommand,
    IssuedUserInviteResult, UpdateUserCommand, UserAdminMutationPort, UserInviteLedgerPage,
    UserInviteLedgerQuery, UserInviteRecord, UserMutationRecord, UserRoleChoice,
};
use rustok_core::UserRole;
use uuid::Uuid;

use super::rbac_request_scope::{permissions_for, role_for};

/// Cross-transport guard for user administration.
///
/// The inner provider performs authoritative database checks and serializes
/// role mutations. This decorator additionally preserves the immutable
/// request-effective authority snapshot, so an OAuth token cannot regain
/// permissions removed by its scopes when the provider reads the actor from DB.
pub struct GuardedUserAdminMutationProvider {
    inner: Arc<dyn UserAdminMutationPort>,
}

impl GuardedUserAdminMutationProvider {
    pub fn new(inner: Arc<dyn UserAdminMutationPort>) -> Self {
        Self { inner }
    }

    fn request_permissions(
        context: &AuthAdminMutationContext,
    ) -> Result<Vec<Permission>, AuthAdminMutationError> {
        permissions_for(&context.tenant_id, &context.actor_id).ok_or_else(|| {
            AuthAdminMutationError::Forbidden(
                "user administration requires a request-bound effective permission snapshot"
                    .to_string(),
            )
        })
    }

    fn request_role(
        context: &AuthAdminMutationContext,
    ) -> Result<UserRole, AuthAdminMutationError> {
        role_for(&context.tenant_id, &context.actor_id).ok_or_else(|| {
            AuthAdminMutationError::Forbidden(
                "user administration requires a request-bound role snapshot".to_string(),
            )
        })
    }

    fn require_any(
        context: &AuthAdminMutationContext,
        required: &[Permission],
        message: &str,
    ) -> Result<Vec<Permission>, AuthAdminMutationError> {
        let authority = Self::request_permissions(context)?;
        if required
            .iter()
            .any(|permission| has_effective_permission(&authority, permission))
        {
            Ok(authority)
        } else {
            Err(AuthAdminMutationError::Forbidden(message.to_string()))
        }
    }

    fn parse_role(value: &str) -> Result<UserRole, AuthAdminMutationError> {
        UserRole::from_str(&value.trim().to_ascii_lowercase())
            .map_err(|error| AuthAdminMutationError::Validation(error.to_string()))
    }

    fn validate_role_grant(
        context: &AuthAdminMutationContext,
        authority: &[Permission],
        requested_role: &UserRole,
    ) -> Result<(), AuthAdminMutationError> {
        let actor_role = Self::request_role(context)?;
        rustok_rbac::require_request_role_grant(&actor_role, authority, requested_role)
            .map_err(|error| AuthAdminMutationError::Forbidden(error.to_string()))
    }
}

fn self_lifecycle_change_requested(
    context: &AuthAdminMutationContext,
    command: &UpdateUserCommand,
) -> bool {
    if context.actor_id != command.id {
        return false;
    }

    command.role_target.is_some()
        || command
            .status
            .as_deref()
            .is_some_and(|status| !status.trim().eq_ignore_ascii_case("active"))
}

#[async_trait]
impl UserAdminMutationPort for GuardedUserAdminMutationProvider {
    async fn list_user_role_choices(
        &self,
        context: &AuthAdminMutationContext,
        target_user_id: Option<Uuid>,
    ) -> Result<Vec<UserRoleChoice>, AuthAdminMutationError> {
        Self::require_any(
            context,
            &[Permission::USERS_MANAGE],
            "users:manage required to list role destinations",
        )?;
        self.inner
            .list_user_role_choices(context, target_user_id)
            .await
    }

    async fn create_user(
        &self,
        context: &AuthAdminMutationContext,
        command: CreateUserCommand,
    ) -> Result<UserMutationRecord, AuthAdminMutationError> {
        let authority = Self::require_any(
            context,
            &[Permission::USERS_CREATE, Permission::USERS_MANAGE],
            "users:create or users:manage required",
        )?;
        // A role string that is not a built-in role is a tenant-defined
        // custom role slug: the provider validates its shape, existence
        // and the actor's authority ceiling; the guard only requires
        // the manage permission up front.
        let role = match Self::parse_role(
            command
                .role_target
                .as_ref()
                .map_or("customer", |target| target.slug.as_str()),
        ) {
            Ok(role) => role,
            Err(_) => {
                if !has_effective_permission(&authority, &Permission::USERS_MANAGE) {
                    return Err(AuthAdminMutationError::Forbidden(
                        "users:manage required to create users with custom roles".to_string(),
                    ));
                }
                UserRole::Customer
            }
        };
        let creates_non_active_user = command
            .status
            .as_deref()
            .is_some_and(|status| !status.trim().eq_ignore_ascii_case("active"));

        if (role != UserRole::Customer || creates_non_active_user)
            && !has_effective_permission(&authority, &Permission::USERS_MANAGE)
        {
            return Err(AuthAdminMutationError::Forbidden(
                "users:manage required to create privileged or disabled users".to_string(),
            ));
        }
        if role != UserRole::Customer {
            Self::validate_role_grant(context, &authority, &role)?;
        }

        self.inner.create_user(context, command).await
    }

    async fn update_user(
        &self,
        context: &AuthAdminMutationContext,
        command: UpdateUserCommand,
    ) -> Result<UserMutationRecord, AuthAdminMutationError> {
        if self_lifecycle_change_requested(context, &command) {
            return Err(AuthAdminMutationError::Forbidden(
                "cannot change your own role or disable your own account".to_string(),
            ));
        }

        let authority = Self::require_any(
            context,
            &[Permission::USERS_UPDATE, Permission::USERS_MANAGE],
            "users:update or users:manage required",
        )?;
        if (command.role_target.is_some() || command.status.is_some())
            && !has_effective_permission(&authority, &Permission::USERS_MANAGE)
        {
            return Err(AuthAdminMutationError::Forbidden(
                "users:manage required to change user role or status".to_string(),
            ));
        }
        if let Some(target) = command.role_target.as_ref() {
            // Custom role slugs fall through to the provider (the
            // USERS_MANAGE requirement above already covers them);
            // built-in role grants keep the hierarchy check here.
            if let Some(role) = Self::parse_role(&target.slug)
                .ok()
                .filter(|r| *r != UserRole::Customer)
            {
                Self::validate_role_grant(context, &authority, &role)?;
            }
        }

        self.inner.update_user(context, command).await
    }

    async fn delete_user(
        &self,
        context: &AuthAdminMutationContext,
        user_id: Uuid,
    ) -> Result<(), AuthAdminMutationError> {
        if context.actor_id == user_id {
            return Err(AuthAdminMutationError::Forbidden(
                "cannot delete your own account through the administrative API".to_string(),
            ));
        }
        Self::require_any(
            context,
            &[Permission::USERS_MANAGE],
            "users:manage required",
        )?;

        self.inner.delete_user(context, user_id).await
    }

    async fn list_invite_role_choices(
        &self,
        context: &AuthAdminMutationContext,
    ) -> Result<Vec<UserRoleChoice>, AuthAdminMutationError> {
        Self::require_any(
            context,
            &[Permission::USERS_MANAGE],
            "users:manage required to list invitation roles",
        )?;
        self.inner.list_invite_role_choices(context).await
    }

    async fn issue_user_invite(
        &self,
        context: &AuthAdminMutationContext,
        command: IssueUserInviteCommand,
    ) -> Result<IssuedUserInviteResult, AuthAdminMutationError> {
        let authority = Self::require_any(
            context,
            &[Permission::USERS_CREATE, Permission::USERS_MANAGE],
            "users:create or users:manage required",
        )?;
        match Self::parse_role(command.requested_role()?) {
            Ok(role) => {
                if role != UserRole::Customer {
                    if !has_effective_permission(&authority, &Permission::USERS_MANAGE) {
                        return Err(AuthAdminMutationError::Forbidden(
                            "users:manage required to invite privileged users".to_string(),
                        ));
                    }
                    Self::validate_role_grant(context, &authority, &role)?;
                }
            }
            Err(_) => {
                // Tenant-defined custom role slug: the provider
                // validates shape, existence and the issuer ceiling.
                if !has_effective_permission(&authority, &Permission::USERS_MANAGE) {
                    return Err(AuthAdminMutationError::Forbidden(
                        "users:manage required to invite users with custom roles".to_string(),
                    ));
                }
            }
        }

        self.inner.issue_user_invite(context, command).await
    }

    async fn list_user_invites(
        &self,
        context: &AuthAdminMutationContext,
        query: UserInviteLedgerQuery,
    ) -> Result<UserInviteLedgerPage, AuthAdminMutationError> {
        Self::require_any(
            context,
            &[Permission::USERS_LIST, Permission::USERS_MANAGE],
            "users:list or users:manage required",
        )?;

        self.inner.list_user_invites(context, query).await
    }

    async fn revoke_user_invite(
        &self,
        context: &AuthAdminMutationContext,
        invite_id: Uuid,
    ) -> Result<UserInviteRecord, AuthAdminMutationError> {
        Self::require_any(
            context,
            &[Permission::USERS_MANAGE],
            "users:manage required",
        )?;

        self.inner.revoke_user_invite(context, invite_id).await
    }
}

#[cfg(test)]
mod tests {
    use super::self_lifecycle_change_requested;
    use rustok_auth::{AuthAdminMutationContext, UpdateUserCommand};
    use uuid::Uuid;

    fn context(actor_id: Uuid) -> AuthAdminMutationContext {
        AuthAdminMutationContext {
            actor_id,
            tenant_id: Uuid::new_v4(),
            request_id: None,
            locale: None,
            principal_kind: Some(rustok_api::AuthPrincipalKind::DirectUser),
            credential_authority: rustok_auth::CredentialAuthority::TrustedInternal,
        }
    }

    fn command(id: Uuid) -> UpdateUserCommand {
        UpdateUserCommand {
            id,
            email: None,
            password: None,
            name: None,
            role_target: None,
            status: None,
            custom_fields: None,
        }
    }

    #[test]
    fn self_role_change_is_rejected() {
        let actor_id = Uuid::new_v4();
        let context = context(actor_id);
        let mut command = command(actor_id);
        command.role_target = Some(rustok_auth::UserRoleTarget {
            id: Uuid::new_v4(),
            slug: "customer".to_string(),
        });

        assert!(self_lifecycle_change_requested(&context, &command));
    }

    #[test]
    fn self_disable_is_rejected_but_profile_update_is_allowed() {
        let actor_id = Uuid::new_v4();
        let context = context(actor_id);
        let mut disabled = command(actor_id);
        disabled.status = Some("inactive".to_string());
        assert!(self_lifecycle_change_requested(&context, &disabled));

        let mut profile = command(actor_id);
        profile.name = Some("New name".to_string());
        profile.status = Some("ACTIVE".to_string());
        assert!(!self_lifecycle_change_requested(&context, &profile));
    }

    #[test]
    fn another_user_lifecycle_change_is_delegated() {
        let actor_id = Uuid::new_v4();
        let context = context(actor_id);
        let mut command = command(Uuid::new_v4());
        command.role_target = Some(rustok_auth::UserRoleTarget {
            id: Uuid::new_v4(),
            slug: "manager".to_string(),
        });
        command.status = Some("inactive".to_string());

        assert!(!self_lifecycle_change_requested(&context, &command));
    }

    #[test]
    fn customer_role_grant_bypasses_hierarchy_validation() {
        let role = super::GuardedUserAdminMutationProvider::parse_role("customer");
        assert_eq!(
            role.ok().filter(|r| *r != rustok_core::UserRole::Customer),
            None
        );
        let admin_role = super::GuardedUserAdminMutationProvider::parse_role("admin");
        assert_eq!(
            admin_role
                .ok()
                .filter(|r| *r != rustok_core::UserRole::Customer),
            Some(rustok_core::UserRole::Admin)
        );
    }
}
