use async_trait::async_trait;
use rustok_api::AuthPrincipalKind;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

use rustok_auth::{
    AcceptInviteRecord, AuthLifecycleContext, AuthLifecycleMutationError, AuthLifecyclePort,
    AuthRefreshRetryKey, AuthSessionRecord, AuthTokenRecord, AuthUserBackfillDbReader,
    AuthUserBackfillReadPort, AuthUserBackfillReadRequest, AuthUserBackfillRecord, AuthUserRecord,
};

use crate::auth::AuthConfig;
use crate::common::RustokSettings;
use crate::models::users;
use crate::services::auth_invite::InviteAcceptanceError;
use crate::services::auth_lifecycle::{AuthLifecycleError, AuthLifecycleService, AuthTokens};
use crate::services::email::spawn_email_verification;
use crate::services::server_runtime_context::{ServerRuntimeContext, ServerRuntimeContextLink};

fn internal_lifecycle_error<E>(error: E) -> AuthLifecycleMutationError
where
    E: std::fmt::Display,
{
    tracing::error!(
        error = %error,
        "Auth lifecycle provider operation failed"
    );
    AuthLifecycleMutationError::Internal("Auth lifecycle operation failed".to_string())
}

fn permission_strings_from_context(context: &AuthLifecycleContext) -> Vec<String> {
    context.permissions.iter().map(|p| p.to_string()).collect()
}

fn map_lifecycle_error(error: AuthLifecycleError) -> AuthLifecycleMutationError {
    match error {
        AuthLifecycleError::EmailAlreadyExists => AuthLifecycleMutationError::EmailAlreadyExists,
        AuthLifecycleError::InvalidCredentials => AuthLifecycleMutationError::InvalidCredentials,
        AuthLifecycleError::UserInactive => AuthLifecycleMutationError::UserInactive,
        AuthLifecycleError::TenantInactive => AuthLifecycleMutationError::TenantUnavailable,
        AuthLifecycleError::AccountLocked => AuthLifecycleMutationError::AccountLocked,
        AuthLifecycleError::EmailNotVerified => AuthLifecycleMutationError::EmailNotVerified,
        AuthLifecycleError::InvalidRefreshToken => AuthLifecycleMutationError::InvalidRefreshToken,
        AuthLifecycleError::RefreshAlreadyRotated => {
            AuthLifecycleMutationError::RefreshAlreadyRotated
        }
        AuthLifecycleError::SessionLineageMismatch => {
            AuthLifecycleMutationError::SessionLineageMismatch
        }
        AuthLifecycleError::SessionExpired => AuthLifecycleMutationError::SessionExpired,
        AuthLifecycleError::UserNotFound => AuthLifecycleMutationError::UserNotFound,
        AuthLifecycleError::InvalidResetToken => AuthLifecycleMutationError::InvalidResetToken,
        AuthLifecycleError::InvalidVerificationToken => {
            AuthLifecycleMutationError::InvalidVerificationToken
        }
        AuthLifecycleError::InvalidEmailChangeToken => {
            AuthLifecycleMutationError::InvalidEmailChangeToken
        }
        AuthLifecycleError::EmailDeliveryUnavailable => {
            AuthLifecycleMutationError::EmailDeliveryUnavailable
        }
        AuthLifecycleError::Validation(message) => AuthLifecycleMutationError::Validation(message),
        AuthLifecycleError::Internal(err) => AuthLifecycleMutationError::Internal(err.to_string()),
    }
}

fn map_invite_error(error: InviteAcceptanceError) -> AuthLifecycleMutationError {
    match error {
        InviteAcceptanceError::InvalidToken => AuthLifecycleMutationError::InvalidInviteToken,
        InviteAcceptanceError::EmailAlreadyExists => AuthLifecycleMutationError::EmailAlreadyExists,
        InviteAcceptanceError::Validation(message) => {
            AuthLifecycleMutationError::Validation(message)
        }
        InviteAcceptanceError::Internal(err) => {
            AuthLifecycleMutationError::Internal(err.to_string())
        }
    }
}

pub struct ServerAuthLifecycleProvider {
    runtime_ctx: ServerRuntimeContextLink,
    auth_config: AuthConfig,
}

impl ServerAuthLifecycleProvider {
    pub fn new(runtime_ctx: ServerRuntimeContext, auth_config: AuthConfig) -> Self {
        Self {
            runtime_ctx: ServerRuntimeContextLink::standalone(runtime_ctx),
            auth_config,
        }
    }

    pub(crate) fn attached(runtime_ctx: &ServerRuntimeContext, auth_config: AuthConfig) -> Self {
        Self {
            runtime_ctx: ServerRuntimeContextLink::attached(runtime_ctx),
            auth_config,
        }
    }

    fn runtime(&self) -> Result<ServerRuntimeContext, AuthLifecycleMutationError> {
        self.runtime_ctx.resolve().map_err(internal_lifecycle_error)
    }

    fn ensure_registration_enabled(
        settings: &RustokSettings,
    ) -> Result<(), AuthLifecycleMutationError> {
        if !settings.features.registration_enabled {
            return Err(AuthLifecycleMutationError::Validation(
                "Registration is disabled".to_string(),
            ));
        }
        if settings.features.invite_only_registration {
            return Err(AuthLifecycleMutationError::Validation(
                "Registration is available by invitation only".to_string(),
            ));
        }
        Ok(())
    }

    async fn token_record(
        &self,
        runtime: &ServerRuntimeContext,
        user: users::Model,
        mut tokens: AuthTokens,
    ) -> Result<AuthTokenRecord, AuthLifecycleMutationError> {
        // The permission snapshot travels with the issued tokens: the
        // lifecycle service resolves it on the same transaction that
        // created the session, so a resolution failure aborts the
        // authentication before anything is persisted and no
        // post-issuance compensation is needed here. Observe the current
        // committed session before disclosing the prepared credentials.
        tokens
            .revalidate_persisted_for_publication(runtime.db(), &self.auth_config, &user)
            .await
            .map_err(map_lifecycle_error)?;
        Ok(AuthTokenRecord {
            access_token: tokens.access_token,
            refresh_token: tokens.refresh_token,
            expires_in: tokens.expires_in,
            user: AuthUserRecord {
                id: user.id,
                email: user.email,
                name: user.name,
                role: tokens.effective_role,
                status: user.status.to_string(),
                permissions: tokens.permissions,
            },
        })
    }

    fn require_direct_user_id(
        context: &AuthLifecycleContext,
    ) -> Result<uuid::Uuid, AuthLifecycleMutationError> {
        if context.principal_kind != Some(AuthPrincipalKind::DirectUser) {
            return Err(AuthLifecycleMutationError::Unauthorized);
        }
        Self::require_user_id(context)
    }

    fn require_direct_session_id(
        context: &AuthLifecycleContext,
    ) -> Result<uuid::Uuid, AuthLifecycleMutationError> {
        if context.principal_kind != Some(AuthPrincipalKind::DirectUser) {
            return Err(AuthLifecycleMutationError::Unauthorized);
        }
        Self::require_session_id(context)
    }

    fn require_direct_authority(
        context: &AuthLifecycleContext,
    ) -> Result<(uuid::Uuid, rustok_auth::CredentialAuthority), AuthLifecycleMutationError> {
        let user_id = Self::require_direct_user_id(context)?;
        let session_id = Self::require_direct_session_id(context)?;
        let authority =
            crate::services::rbac_request_scope::credential_for(&context.tenant_id, &user_id)
                .flatten()
                .and_then(|evidence| evidence.typed())
                .filter(|authority| {
                    matches!(
                        authority,
                        rustok_auth::CredentialAuthority::DirectSession { session_id: admitted, .. }
                            if *admitted == session_id
                    )
                })
                .ok_or(AuthLifecycleMutationError::Unauthorized)?;
        Ok((user_id, authority))
    }

    fn require_user_id(
        context: &AuthLifecycleContext,
    ) -> Result<uuid::Uuid, AuthLifecycleMutationError> {
        context
            .user_id
            .ok_or(AuthLifecycleMutationError::Unauthorized)
    }

    fn require_session_id(
        context: &AuthLifecycleContext,
    ) -> Result<uuid::Uuid, AuthLifecycleMutationError> {
        context
            .session_id
            .ok_or(AuthLifecycleMutationError::Unauthorized)
    }
}

#[async_trait]
impl AuthLifecyclePort for ServerAuthLifecycleProvider {
    async fn current_user(
        &self,
        context: &AuthLifecycleContext,
    ) -> Result<AuthUserRecord, AuthLifecycleMutationError> {
        let runtime = self.runtime()?;
        let user_id = Self::require_direct_user_id(context)?;
        let user = users::Entity::find_by_id(user_id)
            .filter(users::Column::TenantId.eq(context.tenant_id))
            .one(runtime.db())
            .await
            .map_err(internal_lifecycle_error)?
            .ok_or(AuthLifecycleMutationError::Unauthorized)?;

        let role = AuthLifecycleService::resolve_effective_role(
            runtime.db(),
            context.tenant_id,
            user.id,
        )
        .await
        .map_err(map_lifecycle_error)?;

        Ok(AuthUserRecord {
            id: user.id,
            email: user.email,
            name: user.name,
            role,
            status: user.status.to_string(),
            permissions: permission_strings_from_context(context),
        })
    }

    async fn list_sessions(
        &self,
        context: &AuthLifecycleContext,
        limit: u64,
        after: Option<uuid::Uuid>,
    ) -> Result<Vec<AuthSessionRecord>, AuthLifecycleMutationError> {
        let runtime = self.runtime()?;
        let (user_id, authority) = Self::require_direct_authority(context)?;
        AuthLifecycleService::list_sessions_runtime(
            &runtime,
            context.tenant_id,
            user_id,
            authority,
            limit,
            after,
        )
        .await
        .map(|sessions| {
            sessions
                .into_iter()
                .map(|session| AuthSessionRecord {
                    expires_at: session.effective_expires_at(),
                    id: session.id,
                    ip_address: session.ip_address,
                    user_agent: session.user_agent,
                    last_used_at: session
                        .last_used_at
                        .map(|value| value.with_timezone(&chrono::Utc)),
                    created_at: session.created_at.with_timezone(&chrono::Utc),
                })
                .collect()
        })
        .map_err(map_lifecycle_error)
    }

    async fn sign_in(
        &self,
        context: &AuthLifecycleContext,
        email: String,
        password: String,
    ) -> Result<AuthTokenRecord, AuthLifecycleMutationError> {
        let runtime = self.runtime()?;
        let (user, tokens) = AuthLifecycleService::login_runtime(
            &runtime,
            &self.auth_config,
            context.tenant_id,
            &email,
            &password,
            None,
            None,
            runtime.settings().features.email_verification,
        )
        .await
        .map_err(map_lifecycle_error)?;
        self.token_record(&runtime, user, tokens).await
    }

    async fn sign_up(
        &self,
        context: &AuthLifecycleContext,
        email: String,
        password: String,
        name: Option<String>,
    ) -> Result<AuthTokenRecord, AuthLifecycleMutationError> {
        let runtime = self.runtime()?;
        Self::ensure_registration_enabled(runtime.settings())?;
        let (user, tokens) = AuthLifecycleService::register_runtime(
            &runtime,
            &self.auth_config,
            context.tenant_id,
            &email,
            &password,
            name,
        )
        .await
        .map_err(map_lifecycle_error)?;
        if runtime.settings().features.email_verification {
            spawn_email_verification(
                &runtime,
                &self.auth_config,
                &user,
                context.locale.as_str(),
            );
        }
        self.token_record(&runtime, user, tokens).await
    }

    async fn refresh_token(
        &self,
        context: &AuthLifecycleContext,
        refresh_token: String,
        retry_key: Option<AuthRefreshRetryKey>,
        expected_session_id: Option<uuid::Uuid>,
    ) -> Result<AuthTokenRecord, AuthLifecycleMutationError> {
        let runtime = self.runtime()?;
        let (user, tokens) = AuthLifecycleService::refresh_runtime(
            &runtime,
            &self.auth_config,
            context.tenant_id,
            &refresh_token,
            runtime.settings().features.email_verification,
            retry_key.as_ref(),
            expected_session_id,
        )
        .await
        .map_err(map_lifecycle_error)?;
        self.token_record(&runtime, user, tokens).await
    }

    async fn forgot_password(
        &self,
        context: &AuthLifecycleContext,
        email: String,
    ) -> Result<(), AuthLifecycleMutationError> {
        let runtime = self.runtime()?;
        AuthLifecycleService::request_password_reset_runtime(
            &runtime,
            &self.auth_config,
            context.tenant_id,
            &email,
            context.locale.as_str(),
        )
        .await
        .map_err(map_lifecycle_error)
    }

    async fn update_profile(
        &self,
        context: &AuthLifecycleContext,
        name: Option<String>,
    ) -> Result<AuthUserRecord, AuthLifecycleMutationError> {
        let runtime = self.runtime()?;
        let (user_id, authority) = Self::require_direct_authority(context)?;
        let updated = AuthLifecycleService::update_profile_runtime(
            &runtime,
            context.tenant_id,
            user_id,
            authority,
            name,
        )
        .await
        .map_err(map_lifecycle_error)?;

        let role = AuthLifecycleService::resolve_effective_role(
            runtime.db(),
            context.tenant_id,
            updated.id,
        )
        .await
        .map_err(map_lifecycle_error)?;

        Ok(AuthUserRecord {
            id: updated.id,
            email: updated.email,
            name: updated.name,
            role,
            status: updated.status.to_string(),
            permissions: permission_strings_from_context(context),
        })
    }

    async fn request_email_change(
        &self,
        context: &AuthLifecycleContext,
        new_email: String,
        current_password: String,
    ) -> Result<(), AuthLifecycleMutationError> {
        let runtime = self.runtime()?;
        let (user_id, authority) = Self::require_direct_authority(context)?;
        AuthLifecycleService::request_email_change_runtime(
            &runtime,
            context.tenant_id,
            user_id,
            authority,
            &current_password,
            &new_email,
            context.locale.as_str(),
        )
        .await
        .map_err(map_lifecycle_error)
    }

    async fn confirm_email_change(
        &self,
        context: &AuthLifecycleContext,
        token: String,
    ) -> Result<String, AuthLifecycleMutationError> {
        let runtime = self.runtime()?;
        let authenticated = match context.principal_kind.as_ref() {
            Some(&AuthPrincipalKind::DirectUser) => Some(Self::require_direct_authority(context)?),
            Some(_) => return Err(AuthLifecycleMutationError::Unauthorized),
            None if context.user_id.is_none() && context.session_id.is_none() => None,
            None => return Err(AuthLifecycleMutationError::Unauthorized),
        };

        AuthLifecycleService::confirm_email_change_runtime(
            &runtime,
            context.tenant_id,
            &token,
            authenticated,
            context.locale.as_str(),
        )
        .await
        .map_err(map_lifecycle_error)
    }

    async fn change_password(
        &self,
        context: &AuthLifecycleContext,
        current_password: String,
        new_password: String,
    ) -> Result<(), AuthLifecycleMutationError> {
        let runtime = self.runtime()?;
        let (user_id, authority) = Self::require_direct_authority(context)?;
        AuthLifecycleService::change_password_runtime(
            &runtime,
            context.tenant_id,
            user_id,
            authority,
            &current_password,
            &new_password,
            self.auth_config.min_password_length(),
        )
        .await
        .map_err(map_lifecycle_error)
    }

    async fn reset_password(
        &self,
        context: &AuthLifecycleContext,
        token: String,
        new_password: String,
    ) -> Result<(), AuthLifecycleMutationError> {
        let runtime = self.runtime()?;
        AuthLifecycleService::confirm_bound_password_reset_runtime(
            &runtime,
            &self.auth_config,
            context.tenant_id,
            &token,
            &new_password,
        )
        .await
        .map_err(map_lifecycle_error)
    }

    async fn logout(
        &self,
        context: &AuthLifecycleContext,
    ) -> Result<(), AuthLifecycleMutationError> {
        let runtime = self.runtime()?;
        let (user_id, authority) = Self::require_direct_authority(context)?;
        AuthLifecycleService::logout_runtime(
            &runtime,
            context.tenant_id,
            user_id,
            authority,
        )
        .await
        .map_err(map_lifecycle_error)
    }

    async fn revoke_session(
        &self,
        context: &AuthLifecycleContext,
        session_id: uuid::Uuid,
    ) -> Result<bool, AuthLifecycleMutationError> {
        let runtime = self.runtime()?;
        let (user_id, authority) = Self::require_direct_authority(context)?;
        AuthLifecycleService::revoke_session_runtime(
            &runtime,
            context.tenant_id,
            user_id,
            authority,
            session_id,
        )
        .await
        .map_err(map_lifecycle_error)
    }

    async fn revoke_all_sessions(
        &self,
        context: &AuthLifecycleContext,
    ) -> Result<u64, AuthLifecycleMutationError> {
        let runtime = self.runtime()?;
        let (user_id, authority) = Self::require_direct_authority(context)?;
        AuthLifecycleService::revoke_all_other_sessions_runtime(
            &runtime,
            context.tenant_id,
            user_id,
            authority,
        )
        .await
        .map_err(map_lifecycle_error)
    }

    async fn accept_invite(
        &self,
        context: &AuthLifecycleContext,
        token: String,
        password: String,
        name: Option<String>,
    ) -> Result<AcceptInviteRecord, AuthLifecycleMutationError> {
        let runtime = self.runtime()?;
        let accepted = AuthLifecycleService::accept_invite_once_runtime_with_locale(
            &runtime,
            &self.auth_config,
            context.tenant_id,
            &token,
            &password,
            name,
            context.locale.as_str(),
        )
        .await
        .map_err(map_invite_error)?;

        Ok(AcceptInviteRecord {
            email: accepted.email,
            role: accepted.role,
        })
    }
}

#[async_trait]
impl AuthUserBackfillReadPort for ServerAuthLifecycleProvider {
    async fn list_users_for_profile_backfill(
        &self,
        request: AuthUserBackfillReadRequest,
    ) -> Result<Vec<AuthUserBackfillRecord>, AuthLifecycleMutationError> {
        let runtime = self.runtime()?;
        AuthUserBackfillDbReader::new(runtime.db().clone())
            .list_users_for_profile_backfill(request)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::{ServerAuthLifecycleProvider, map_lifecycle_error};
    use crate::services::auth_lifecycle::AuthLifecycleError;
    use rustok_api::AuthPrincipalKind;
    use rustok_auth::{AuthLifecycleContext, AuthLifecycleMutationError};

    fn context(kind: Option<AuthPrincipalKind>) -> AuthLifecycleContext {
        AuthLifecycleContext {
            tenant_id: uuid::Uuid::new_v4(),
            user_id: Some(uuid::Uuid::new_v4()),
            session_id: Some(uuid::Uuid::new_v4()),
            principal_kind: kind,
            permissions: Vec::new(),
            locale: rustok_core::Locale::default(),
        }
    }

    #[test]
    fn attached_auth_lifecycle_provider_does_not_keep_runtime_alive() {
        use std::sync::Arc;
        use crate::services::server_runtime_context::ServerRuntimeContext;

        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            Default::default(),
        );
        let marker = Arc::new(());
        let weak = Arc::downgrade(&marker);
        ctx.shared_insert(marker);
        let provider = Arc::new(ServerAuthLifecycleProvider::attached(
            &ctx,
            crate::auth::test_auth_config("test-secret-key-for-unit-tests-only-32bytes!".into()),
        ));
        ctx.shared_insert(rustok_auth::AuthLifecycleRuntime::new(provider.clone()));
        assert!(provider.runtime().unwrap().same_runtime(&ctx));

        drop(ctx);
        assert!(weak.upgrade().is_none());
        assert!(matches!(provider.runtime(), Err(AuthLifecycleMutationError::Internal(_))));
    }

    #[test]
    fn tenant_admission_failure_preserves_non_disclosing_transport_semantics() {
        assert_eq!(
            map_lifecycle_error(AuthLifecycleError::TenantInactive),
            AuthLifecycleMutationError::TenantUnavailable,
        );
        assert!(matches!(
            crate::error::Error::from(AuthLifecycleError::TenantInactive),
            crate::error::Error::NotFound
        ));
    }

    #[test]
    fn invalid_verification_token_remains_a_credential_failure() {
        assert_eq!(
            map_lifecycle_error(AuthLifecycleError::InvalidVerificationToken),
            AuthLifecycleMutationError::InvalidVerificationToken,
        );
    }

    #[test]
    fn direct_self_service_requires_canonical_direct_user_principal() {
        let direct = context(Some(AuthPrincipalKind::DirectUser));
        assert!(ServerAuthLifecycleProvider::require_direct_user_id(&direct).is_ok());
        assert!(ServerAuthLifecycleProvider::require_direct_session_id(&direct).is_ok());
        // A principal label and two UUIDs are not admitted credential evidence.
        assert!(matches!(
            ServerAuthLifecycleProvider::require_direct_authority(&direct),
            Err(AuthLifecycleMutationError::Unauthorized)
        ));

        for kind in [
            None,
            Some(AuthPrincipalKind::DelegatedUser),
            Some(AuthPrincipalKind::Service),
        ] {
            let context = context(kind);
            assert!(matches!(
                ServerAuthLifecycleProvider::require_direct_user_id(&context),
                Err(AuthLifecycleMutationError::Unauthorized)
            ));
            assert!(matches!(
                ServerAuthLifecycleProvider::require_direct_session_id(&context),
                Err(AuthLifecycleMutationError::Unauthorized)
            ));
        }
    }
}
