/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rustok_api::AuthPrincipalKind;
use thiserror::Error;
use uuid::Uuid;

/// Exact persisted OAuth access registration admitted by the host. No raw JWT
/// or plaintext secret crosses the admin port. Not a transport input DTO.
#[derive(Clone, PartialEq, Eq)]
pub struct OAuthAdminCredentialEvidence {
    pub registration_id: Uuid,
    pub app_id: Uuid,
    pub client_id: Uuid,
    pub token_hash: String,
    pub issued_at: DateTime<Utc>,
    pub consent_granted_at: Option<DateTime<chrono::FixedOffset>>,
    pub scopes: Vec<String>,
}

impl std::fmt::Debug for OAuthAdminCredentialEvidence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthAdminCredentialEvidence")
            .field("registration_id", &self.registration_id)
            .field("app_id", &self.app_id)
            .field("client_id", &self.client_id)
            .field("issued_at", &self.issued_at)
            .field("consent_granted_at", &self.consent_granted_at)
            .finish_non_exhaustive()
    }
}

/// Host-admitted facts; constructing this value alone never grants authority.
/// The host verifies exact provenance and live owner state on the transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CredentialAuthority {
    DirectSession {
        session_id: Uuid,
        expires_at: DateTime<Utc>,
        recovery_revision: i64,
    },
    DelegatedOAuth {
        registration: OAuthAdminCredentialEvidence,
        expires_at: DateTime<Utc>,
        recovery_revision: i64,
    },
    ServiceOAuth {
        registration: OAuthAdminCredentialEvidence,
        expires_at: DateTime<Utc>,
    },
    /// Explicit non-bearer internal intent. The server's authenticated admin
    /// ports do not admit it in production; use owner maintenance APIs instead.
    TrustedInternal,
}

impl CredentialAuthority {
    pub fn principal_kind(&self) -> Option<AuthPrincipalKind> {
        match self {
            Self::DirectSession { .. } => Some(AuthPrincipalKind::DirectUser),
            Self::DelegatedOAuth { .. } => Some(AuthPrincipalKind::DelegatedUser),
            Self::ServiceOAuth { .. } => Some(AuthPrincipalKind::Service),
            Self::TrustedInternal => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthAdminMutationContext {
    pub actor_id: Uuid,
    pub tenant_id: Uuid,
    pub request_id: Option<String>,
    pub locale: Option<String>,
    /// Mandatory typed credential. Keep the classification for compatibility
    /// with read/preflight guards; the host rejects disagreement with evidence.
    pub principal_kind: Option<AuthPrincipalKind>,
    pub credential_authority: CredentialAuthority,
}

/// Transport-neutral request identity projection. The resolver corroborates
/// these facts with the host's actual admitted credential; this DTO is not
/// evidence of admission on its own.
pub struct AdminCredentialRequest<'a> {
    pub tenant_id: Uuid,
    pub user_id: Uuid,
    pub session_id: Uuid,
    pub client_id: Option<Uuid>,
    pub grant_type: &'a str,
    pub scopes: &'a [String],
}

/// Host-only adapter from admitted request facts to a bound owner context.
/// Missing providers or mismatched/invalidated requests must fail closed.
pub trait AuthAdminCredentialResolver: Send + Sync {
    fn bind(
        &self,
        auth: AdminCredentialRequest<'_>,
        principal_kind: AuthPrincipalKind,
        locale: Option<String>,
    ) -> Result<AuthAdminMutationContext, AuthAdminMutationError>;
}

#[derive(Clone)]
pub struct AuthAdminCredentialResolverHandle(pub Arc<dyn AuthAdminCredentialResolver>);

#[derive(Clone, PartialEq, Eq)]
pub struct CreateUserCommand {
    pub email: String,
    pub password: String,
    pub name: Option<String>,
    /// If omitted, use the owner-managed default Customer role.
    pub role_target: Option<UserRoleTarget>,
    pub status: Option<String>,
    pub custom_fields: Option<serde_json::Value>,
}

impl std::fmt::Debug for CreateUserCommand {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CreateUserCommand")
            .field("email", &self.email)
            .field("password", &"<redacted>")
            .field("name", &self.name)
            .field("role_target", &self.role_target)
            .field("status", &self.status)
            .field("custom_fields", &self.custom_fields)
            .finish()
    }
}

/// Exact persisted role destination for user creation or assignment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserRoleTarget {
    pub id: Uuid,
    pub slug: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct UpdateUserCommand {
    pub id: Uuid,
    pub email: Option<String>,
    pub password: Option<String>,
    pub name: Option<String>,
    /// The owner verifies the UUID and slug together under the write lock.
    pub role_target: Option<UserRoleTarget>,
    pub status: Option<String>,
    pub custom_fields: Option<serde_json::Value>,
}

impl std::fmt::Debug for UpdateUserCommand {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("UpdateUserCommand")
            .field("id", &self.id)
            .field("email", &self.email)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("name", &self.name)
            .field("role_target", &self.role_target)
            .field("status", &self.status)
            .field("custom_fields", &self.custom_fields)
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserMutationRecord {
    pub id: Uuid,
    pub email: String,
    pub name: Option<String>,
    pub role: String,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub tenant_name: Option<String>,
    pub tenant_id: Uuid,
    pub metadata: serde_json::Value,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreateOAuthAppCommand {
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub icon_url: Option<String>,
    pub app_type: String,
    pub redirect_uris: Vec<String>,
    pub scopes: Vec<String>,
    pub grant_types: Vec<String>,
    pub granted_permissions: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateOAuthAppCommand {
    pub id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub icon_url: Option<String>,
    pub redirect_uris: Vec<String>,
    pub scopes: Vec<String>,
    pub grant_types: Vec<String>,
    pub granted_permissions: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OAuthAppMutationRecord {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub icon_url: Option<String>,
    pub app_type: String,
    pub client_id: Uuid,
    pub redirect_uris: Vec<String>,
    pub scopes: Vec<String>,
    pub grant_types: Vec<String>,
    pub granted_permissions: Vec<String>,
    pub manifest_ref: Option<String>,
    pub auto_created: bool,
    pub managed_by_manifest: bool,
    pub is_active: bool,
    pub can_edit: bool,
    pub can_rotate_secret: bool,
    pub can_revoke: bool,
    pub active_token_count: i64,
    pub last_used_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AuthorizedOAuthAppRecord {
    pub app: OAuthAppMutationRecord,
    pub scopes: Vec<String>,
    pub granted_at: DateTime<Utc>,
}

#[derive(Clone, PartialEq)]
pub struct OAuthAppCreationResult {
    pub app: OAuthAppMutationRecord,
    pub client_secret: Option<String>,
}

impl std::fmt::Debug for OAuthAppCreationResult {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OAuthAppCreationResult")
            .field("app", &self.app)
            .field("client_secret", &"<redacted>")
            .finish()
    }
}

#[derive(Clone, PartialEq)]
pub struct OAuthAppSecretResult {
    pub app: OAuthAppMutationRecord,
    pub client_secret: String,
}

impl std::fmt::Debug for OAuthAppSecretResult {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OAuthAppSecretResult")
            .field("app", &self.app)
            .field("client_secret", &"<redacted>")
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssueUserInviteCommand {
    pub email: String,
    /// Slug-only GraphQL compatibility, mutually exclusive with role_target.
    pub role: Option<String>,
    pub role_target: Option<UserRoleTarget>,
}

impl IssueUserInviteCommand {
    pub fn requested_role(&self) -> Result<&str, AuthAdminMutationError> {
        match (&self.role, &self.role_target) {
            (Some(_), Some(_)) => Err(AuthAdminMutationError::Validation(
                "Specify role or roleTarget, not both".into(),
            )),
            (None, Some(target)) if target.id.is_nil() || target.slug.is_empty() => Err(
                AuthAdminMutationError::Validation("Invalid invitation role target".into()),
            ),
            (None, Some(target)) => Ok(&target.slug),
            (Some(slug), None) => Ok(slug),
            (None, None) => Ok("customer"),
        }
    }
}

#[cfg(test)]
#[test]
fn invite_role_arguments_keep_default_legacy_and_exact_targets_distinct() {
    let mut command = IssueUserInviteCommand {
        email: "invitee@example.test".into(),
        role: None,
        role_target: None,
    };
    assert_eq!(command.requested_role().unwrap(), "customer");
    command.role = Some("manager".into());
    assert_eq!(command.requested_role().unwrap(), "manager");
    command.role_target = Some(UserRoleTarget {
        id: Uuid::new_v4(),
        slug: "editor".into(),
    });
    assert!(command.requested_role().is_err());
    command.role = None;
    assert_eq!(command.requested_role().unwrap(), "editor");
    command.role_target.as_mut().unwrap().id = Uuid::nil();
    assert!(command.requested_role().is_err());
}

/// The observable ledger state, not a guarantee that current policy accepts
/// the link. The owner derives it without returning consumption credentials.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserInviteStatus {
    Issued,
    Used,
    Expired,
    Revoked,
}

impl UserInviteStatus {
    pub fn from_ledger(
        revoked: bool,
        consumed: bool,
        expires_at: DateTime<Utc>,
        observed_at: DateTime<Utc>,
    ) -> Self {
        if revoked {
            Self::Revoked
        } else if consumed {
            Self::Used
        } else if expires_at <= observed_at {
            Self::Expired
        } else {
            Self::Issued
        }
    }
}

#[cfg(test)]
#[test]
fn invitation_status_preserves_terminal_evidence_and_expires_at_the_boundary() {
    let expiry = DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap();
    let earlier = expiry - chrono::Duration::nanoseconds(1);
    let later = expiry + chrono::Duration::seconds(1);
    assert_eq!(
        UserInviteStatus::from_ledger(false, false, expiry, earlier),
        UserInviteStatus::Issued
    );
    assert_eq!(
        UserInviteStatus::from_ledger(false, false, expiry, expiry),
        UserInviteStatus::Expired
    );
    assert_eq!(
        UserInviteStatus::from_ledger(false, true, expiry, later),
        UserInviteStatus::Used
    );
    assert_eq!(
        UserInviteStatus::from_ledger(true, false, expiry, later),
        UserInviteStatus::Revoked
    );
}

#[derive(Clone, Debug, PartialEq)]
pub struct UserInviteRecord {
    pub status: UserInviteStatus,
    pub id: Uuid,
    pub email: String,
    pub role: String,
    pub issued_by: Option<Uuid>,
    pub expires_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// Result of issuing an invitation — includes the plaintext token,
/// returned exactly once to the issuing administrator, who delivers it
/// to the invitee out of band. Only its SHA-256 digest is persisted.
#[derive(Clone, PartialEq)]
pub struct IssuedUserInviteResult {
    pub invite: UserInviteRecord,
    pub token: String,
}

impl std::fmt::Debug for IssuedUserInviteResult {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("IssuedUserInviteResult")
            .field("invite", &self.invite)
            .field("token", &"<redacted>")
            .finish()
    }
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum AuthAdminMutationError {
    #[error("authentication required")]
    Unauthorized,
    #[error("permission denied: {0}")]
    Forbidden(String),
    #[error("invalid auth admin mutation: {0}")]
    Validation(String),
    #[error("custom field validation failed: {0}")]
    CustomFieldsValidation(serde_json::Value),
    #[error("auth admin resource not found: {0}")]
    NotFound(String),
    #[error("auth admin mutation conflict: {0}")]
    Conflict(String),
    #[error("auth admin mutation failed: {0}")]
    Internal(String),
}

/// Persisted destination offered to a user administrator. This is a read
/// projection, not evidence that the actor may grant the role to a target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserRoleChoice {
    pub id: Uuid,
    pub slug: String,
    pub display_name: String,
}

/// Bind an authenticated Auth admin transport to the independently resolved
/// tenant before binding credentials or invoking an administration operation.
pub fn require_auth_admin_tenant_match(
    authenticated_tenant_id: Uuid,
    resolved_tenant_id: Uuid,
) -> Result<(), AuthAdminMutationError> {
    if authenticated_tenant_id.is_nil() || authenticated_tenant_id != resolved_tenant_id {
        return Err(AuthAdminMutationError::Unauthorized);
    }
    Ok(())
}

#[async_trait]
pub trait UserAdminMutationPort: Send + Sync {
    /// Requires users:manage. Without a target, read the advisory explicit
    /// role destinations for creating a user. With a target, read the
    /// advisory destinations for replacing that user's roles in this tenant.
    /// Default Customer creation does not depend on this projection.
    async fn list_user_role_choices(
        &self,
        context: &AuthAdminMutationContext,
        target_user_id: Option<Uuid>,
    ) -> Result<Vec<UserRoleChoice>, AuthAdminMutationError>;

    async fn create_user(
        &self,
        context: &AuthAdminMutationContext,
        command: CreateUserCommand,
    ) -> Result<UserMutationRecord, AuthAdminMutationError>;

    async fn update_user(
        &self,
        context: &AuthAdminMutationContext,
        command: UpdateUserCommand,
    ) -> Result<UserMutationRecord, AuthAdminMutationError>;

    async fn delete_user(
        &self,
        context: &AuthAdminMutationContext,
        user_id: Uuid,
    ) -> Result<(), AuthAdminMutationError>;

    /// Requires users:manage. Advisory, non-default invitation destinations;
    /// dynamic artifact authority cannot be delegated by an invite.
    async fn list_invite_role_choices(
        &self,
        context: &AuthAdminMutationContext,
    ) -> Result<Vec<UserRoleChoice>, AuthAdminMutationError>;

    async fn issue_user_invite(
        &self,
        context: &AuthAdminMutationContext,
        command: IssueUserInviteCommand,
    ) -> Result<IssuedUserInviteResult, AuthAdminMutationError>;

    /// Snapshot of the tenant's invitation ledger, newest first. Includes
    /// terminal states, without exposing credentials or consuming account IDs.
    async fn list_user_invites(
        &self,
        context: &AuthAdminMutationContext,
        limit: u64,
    ) -> Result<Vec<UserInviteRecord>, AuthAdminMutationError>;

    async fn revoke_user_invite(
        &self,
        context: &AuthAdminMutationContext,
        invite_id: Uuid,
    ) -> Result<UserInviteRecord, AuthAdminMutationError>;
}

#[async_trait]
pub trait OAuthAdminPort: Send + Sync {
    async fn list_oauth_apps(
        &self,
        context: &AuthAdminMutationContext,
        app_type: Option<String>,
        limit: u64,
    ) -> Result<Vec<OAuthAppMutationRecord>, AuthAdminMutationError>;

    async fn get_oauth_app(
        &self,
        context: &AuthAdminMutationContext,
        app_id: Uuid,
    ) -> Result<Option<OAuthAppMutationRecord>, AuthAdminMutationError>;

    async fn list_authorized_oauth_apps(
        &self,
        context: &AuthAdminMutationContext,
        limit: u64,
    ) -> Result<Vec<AuthorizedOAuthAppRecord>, AuthAdminMutationError>;

    async fn create_oauth_app(
        &self,
        context: &AuthAdminMutationContext,
        command: CreateOAuthAppCommand,
    ) -> Result<OAuthAppCreationResult, AuthAdminMutationError>;

    async fn update_oauth_app(
        &self,
        context: &AuthAdminMutationContext,
        command: UpdateOAuthAppCommand,
    ) -> Result<OAuthAppMutationRecord, AuthAdminMutationError>;

    async fn rotate_oauth_app_secret(
        &self,
        context: &AuthAdminMutationContext,
        app_id: Uuid,
    ) -> Result<OAuthAppSecretResult, AuthAdminMutationError>;

    async fn revoke_oauth_app(
        &self,
        context: &AuthAdminMutationContext,
        app_id: Uuid,
    ) -> Result<OAuthAppMutationRecord, AuthAdminMutationError>;

    async fn grant_oauth_app_consent(
        &self,
        context: &AuthAdminMutationContext,
        app_id: Uuid,
        scopes: Vec<String>,
    ) -> Result<(), AuthAdminMutationError>;

    async fn revoke_oauth_app_consent(
        &self,
        context: &AuthAdminMutationContext,
        app_id: Uuid,
    ) -> Result<(), AuthAdminMutationError>;
}

#[derive(Clone)]
pub struct UserAdminMutationRuntime {
    port: Arc<dyn UserAdminMutationPort>,
}

impl UserAdminMutationRuntime {
    pub fn new(port: Arc<dyn UserAdminMutationPort>) -> Self {
        Self { port }
    }

    pub fn port(&self) -> &dyn UserAdminMutationPort {
        self.port.as_ref()
    }
}

#[derive(Clone)]
pub struct OAuthAdminRuntime {
    port: Arc<dyn OAuthAdminPort>,
}

impl OAuthAdminRuntime {
    pub fn new(port: Arc<dyn OAuthAdminPort>) -> Self {
        Self { port }
    }

    pub fn port(&self) -> &dyn OAuthAdminPort {
        self.port.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_admin_requires_the_same_non_nil_resolved_tenant() {
        let tenant = Uuid::new_v4();
        let other_tenant = Uuid::new_v4();
        assert_eq!(require_auth_admin_tenant_match(tenant, tenant), Ok(()));
        for (authenticated, resolved) in [
            (tenant, other_tenant),
            (tenant, Uuid::nil()),
            (Uuid::nil(), tenant),
            (Uuid::nil(), Uuid::nil()),
        ] {
            assert_eq!(
                require_auth_admin_tenant_match(authenticated, resolved),
                Err(AuthAdminMutationError::Unauthorized)
            );
        }
    }

    #[test]
    fn credential_debug_never_exposes_registration_digest() {
        let authority = CredentialAuthority::ServiceOAuth {
            registration: OAuthAdminCredentialEvidence {
                registration_id: Uuid::new_v4(),
                app_id: Uuid::new_v4(),
                client_id: Uuid::new_v4(),
                token_hash: "private-registration-digest".into(),
                issued_at: Utc::now(),
                consent_granted_at: None,
                scopes: vec!["settings:manage".into()],
            },
            expires_at: Utc::now(),
        };
        assert_eq!(authority.principal_kind(), Some(AuthPrincipalKind::Service));
        assert!(!format!("{authority:?}").contains("private-registration-digest"));
        assert_eq!(CredentialAuthority::TrustedInternal.principal_kind(), None);
    }

    #[test]
    fn oauth_secret_result_debug_redacts_client_secret() {
        let app = OAuthAppMutationRecord {
            id: Uuid::new_v4(),
            name: "test".to_string(),
            slug: "test".to_string(),
            description: None,
            icon_url: None,
            app_type: "confidential".to_string(),
            client_id: Uuid::new_v4(),
            redirect_uris: vec![],
            scopes: vec![],
            grant_types: vec![],
            granted_permissions: vec![],
            manifest_ref: None,
            auto_created: false,
            managed_by_manifest: false,
            is_active: true,
            can_edit: true,
            can_rotate_secret: true,
            can_revoke: true,
            active_token_count: 0,
            last_used_at: None,
            created_at: Utc::now(),
        };
        let result = OAuthAppSecretResult {
            app,
            client_secret: "super-secret-client-value".to_string(),
        };

        let rendered = format!("{result:?}");
        assert!(!rendered.contains("super-secret-client-value"));
        assert!(rendered.contains("<redacted>"));
    }

    #[test]
    fn mutation_errors_have_stable_operator_safe_categories() {
        assert_eq!(
            AuthAdminMutationError::Forbidden("users:create required".into()).to_string(),
            "permission denied: users:create required"
        );
        assert_eq!(
            AuthAdminMutationError::NotFound("oauth app".into()).to_string(),
            "auth admin resource not found: oauth app"
        );
    }

    #[test]
    fn user_commands_debug_redacts_passwords() {
        let create_cmd = CreateUserCommand {
            email: "user@example.com".to_string(),
            password: "super-secret-password-123".to_string(),
            name: Some("User".to_string()),
            role_target: Some(UserRoleTarget {
                id: Uuid::new_v4(),
                slug: "admin".to_string(),
            }),
            status: Some("Active".to_string()),
            custom_fields: None,
        };
        let create_dbg = format!("{create_cmd:?}");
        assert!(!create_dbg.contains("super-secret-password-123"));
        assert!(create_dbg.contains("<redacted>"));

        let update_cmd = UpdateUserCommand {
            id: Uuid::new_v4(),
            email: None,
            password: Some("new-secret-password-456".to_string()),
            name: None,
            role_target: None,
            status: None,
            custom_fields: None,
        };
        let update_dbg = format!("{update_cmd:?}");
        assert!(!update_dbg.contains("new-secret-password-456"));
        assert!(update_dbg.contains("<redacted>"));
    }
}
