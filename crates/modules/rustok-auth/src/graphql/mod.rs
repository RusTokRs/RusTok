pub mod auth_mutation;
pub mod auth_query;
pub mod auth_types;
pub mod mutation;
pub mod query;
pub mod rate_limit;
pub mod types;

use std::sync::Arc;

use async_graphql::{Context, ErrorExtensions, FieldError, Result};
use rustok_api::{AuthContext, AuthPrincipalContext, TenantContext, graphql::GraphQLError};
use rustok_core::{Locale, ModuleRuntimeExtensions, i18n::translate};

use crate::{
    AuthAdminMutationContext, AuthAdminMutationError, AuthLifecycleContext,
    AuthLifecycleMutationError, AuthLifecycleRuntime, OAuthAdminRuntime,
};

pub use auth_mutation::AuthMutation;
pub use auth_query::AuthQuery;
pub use auth_types::*;
pub use mutation::OAuthMutation;
pub use query::OAuthQuery;
pub use rate_limit::{
    AuthGraphqlRateLimitError, AuthGraphqlRateLimitExceeded, AuthGraphqlRateLimitPolicy,
    AuthGraphqlRateLimiter, AuthGraphqlRateLimiterHandle,
};
pub use types::*;

fn require_auth_context<'a>(ctx: &'a Context<'a>) -> Result<&'a AuthContext> {
    ctx.data::<AuthContext>()
        .map_err(|_| <FieldError as GraphQLError>::unauthenticated())
}

fn optional_auth_context<'a>(ctx: &'a Context<'a>) -> Option<&'a AuthContext> {
    ctx.data::<AuthContext>().ok()
}

fn runtime(ctx: &Context<'_>) -> Result<OAuthAdminRuntime> {
    ctx.data::<Arc<ModuleRuntimeExtensions>>()?
        .get::<OAuthAdminRuntime>()
        .cloned()
        .ok_or_else(|| {
            <FieldError as GraphQLError>::internal_error(
                "OAuthAdminRuntime is not registered; initialize shared host runtime providers",
            )
        })
}

fn auth_runtime(ctx: &Context<'_>) -> Result<AuthLifecycleRuntime> {
    ctx.data::<Arc<ModuleRuntimeExtensions>>()?
        .get::<AuthLifecycleRuntime>()
        .cloned()
        .ok_or_else(|| {
            <FieldError as GraphQLError>::internal_error(
                "AuthLifecycleRuntime is not registered; initialize shared host runtime providers",
            )
        })
}

fn mutation_context(ctx: &Context<'_>, auth: &AuthContext) -> Result<AuthAdminMutationContext> {
    let tenant = ctx
        .data::<TenantContext>()
        .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
    crate::require_auth_admin_tenant_match(auth.tenant_id, tenant.id).map_err(map_error)?;
    let locale = ctx.data::<Locale>().copied().unwrap_or_default();
    let principal_kind = ctx
        .data::<AuthPrincipalContext>()
        .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?
        .kind;
    let extensions = ctx.data::<Arc<ModuleRuntimeExtensions>>()?;
    let resolver = extensions
        .get::<crate::AuthAdminCredentialResolverHandle>()
        .ok_or_else(|| {
            <FieldError as GraphQLError>::internal_error(
                "Auth admin credential resolver is unavailable",
            )
        })?;
    resolver
        .0
        .bind(
            crate::AdminCredentialRequest {
                tenant_id: auth.tenant_id,
                user_id: auth.user_id,
                session_id: auth.session_id,
                client_id: auth.client_id,
                grant_type: &auth.grant_type,
                scopes: &auth.scopes,
            },
            principal_kind,
            Some(locale.as_str().to_string()),
        )
        .map_err(map_error)
}

fn auth_lifecycle_context(
    ctx: &Context<'_>,
    auth: Option<&AuthContext>,
) -> Result<AuthLifecycleContext> {
    let tenant = ctx.data::<TenantContext>()?;
    let locale = ctx.data::<Locale>().copied().unwrap_or_default();
    let user_auth = auth.filter(|auth| auth.grant_type != "client_credentials");
    let principal_kind = ctx
        .data::<AuthPrincipalContext>()
        .ok()
        .map(|context| context.kind);
    Ok(AuthLifecycleContext {
        tenant_id: tenant.id,
        user_id: user_auth.map(|auth| auth.user_id),
        session_id: user_auth.map(|auth| auth.session_id),
        principal_kind,
        permissions: user_auth
            .map(|auth| auth.permissions.clone())
            .unwrap_or_default(),
        locale,
    })
}

fn map_error(error: AuthAdminMutationError) -> FieldError {
    match error {
        AuthAdminMutationError::Unauthorized => <FieldError as GraphQLError>::unauthenticated(),
        AuthAdminMutationError::Forbidden(message) => {
            <FieldError as GraphQLError>::permission_denied(&message)
        }
        AuthAdminMutationError::Validation(message) => {
            <FieldError as GraphQLError>::bad_user_input(&message)
        }
        AuthAdminMutationError::Conflict(message) => {
            <FieldError as GraphQLError>::conflict(&message)
        }
        AuthAdminMutationError::CustomFieldsValidation(fields) => {
            <FieldError as GraphQLError>::bad_user_input(&fields.to_string())
        }
        AuthAdminMutationError::NotFound(message) => {
            <FieldError as GraphQLError>::not_found(&message)
        }
        AuthAdminMutationError::Internal(message) => {
            // Internal detail (database/driver text) is logged, never
            // returned to the client.
            tracing::error!(error = %message, "auth admin mutation failed internally");
            <FieldError as GraphQLError>::internal_error("Internal error")
        }
    }
}

fn unauthenticated_auth_error(message: &str) -> FieldError {
    FieldError::new(message).extend_with(|_, e| {
        e.set(
            "code",
            rustok_api::graphql::ErrorCode::Unauthenticated.as_str(),
        );
    })
}

fn refresh_retry_key(ctx: &Context<'_>) -> Result<Option<crate::AuthRefreshRetryKey>> {
    let Some(headers) = ctx.data_opt::<http::HeaderMap>() else {
        return Ok(None);
    };
    crate::AuthRefreshRetryKey::from_header_values(
        headers
            .get_all(crate::REFRESH_RETRY_KEY_HEADER)
            .iter()
            .map(|value| value.as_bytes()),
    )
    .map_err(|_| <FieldError as GraphQLError>::bad_user_input("Invalid refresh retry key"))
}

fn expected_session_id(ctx: &Context<'_>) -> Result<Option<uuid::Uuid>> {
    let Some(headers) = ctx.data_opt::<http::HeaderMap>() else {
        return Ok(None);
    };
    crate::parse_expected_session_id(
        headers
            .get_all(crate::EXPECTED_SESSION_ID_HEADER)
            .iter()
            .map(|value| value.as_bytes()),
    )
    .map_err(|_| <FieldError as GraphQLError>::bad_user_input("Invalid expected session identity"))
}

fn map_auth_lifecycle_error(ctx: &Context<'_>, error: AuthLifecycleMutationError) -> FieldError {
    let locale = ctx.data::<Locale>().copied().unwrap_or_default();
    let t = |key: &str| translate(locale, key);
    match error {
        AuthLifecycleMutationError::EmailAlreadyExists => {
            <FieldError as GraphQLError>::bad_user_input(&t("auth.email_already_exists"))
        }
        AuthLifecycleMutationError::InvalidCredentials => {
            unauthenticated_auth_error(&t("auth.invalid_credentials"))
        }
        AuthLifecycleMutationError::UserInactive => {
            unauthenticated_auth_error(&t("auth.user_inactive"))
        }
        AuthLifecycleMutationError::TenantUnavailable => {
            <FieldError as GraphQLError>::not_found("Not found")
        }
        AuthLifecycleMutationError::AccountLocked => {
            unauthenticated_auth_error(&t("auth.account_locked"))
        }
        AuthLifecycleMutationError::EmailNotVerified => {
            unauthenticated_auth_error(&t("auth.email_not_verified"))
        }
        AuthLifecycleMutationError::InvalidRefreshToken => {
            unauthenticated_auth_error(&t("auth.invalid_refresh_token"))
        }
        AuthLifecycleMutationError::RefreshAlreadyRotated => {
            <FieldError as GraphQLError>::conflict("Refresh attempt already rotated")
        }
        AuthLifecycleMutationError::SessionLineageMismatch => {
            <FieldError as GraphQLError>::conflict("Session lineage mismatch")
        }
        AuthLifecycleMutationError::SessionExpired => {
            unauthenticated_auth_error(&t("auth.session_expired"))
        }
        AuthLifecycleMutationError::UserNotFound | AuthLifecycleMutationError::Unauthorized => {
            unauthenticated_auth_error(&t("auth.user_not_found"))
        }
        AuthLifecycleMutationError::InvalidResetToken => {
            unauthenticated_auth_error(&t("auth.invalid_reset_token"))
        }
        AuthLifecycleMutationError::InvalidVerificationToken => {
            unauthenticated_auth_error("Invalid verification token")
        }
        AuthLifecycleMutationError::InvalidEmailChangeToken => {
            unauthenticated_auth_error("Invalid or expired email change token")
        }
        AuthLifecycleMutationError::EmailDeliveryUnavailable => {
            tracing::error!("email change requested without an available email delivery provider");
            <FieldError as GraphQLError>::internal_error("Email delivery is unavailable")
        }
        AuthLifecycleMutationError::InvalidInviteToken => {
            unauthenticated_auth_error(&t("auth.invalid_invite_token"))
        }
        AuthLifecycleMutationError::Validation(message) => {
            <FieldError as GraphQLError>::bad_user_input(&message)
        }
        AuthLifecycleMutationError::Internal(message) => {
            tracing::error!(error = %message, "auth lifecycle mutation failed internally");
            <FieldError as GraphQLError>::internal_error("Internal error")
        }
    }
}

#[cfg(test)]
mod tests {
    use async_graphql::ErrorExtensions;

    use crate::AuthAdminMutationError;

    use super::{map_auth_lifecycle_error, map_error};

    struct TenantAdmissionQuery;

    #[async_graphql::Object]
    impl TenantAdmissionQuery {
        async fn admission(&self, ctx: &async_graphql::Context<'_>) -> async_graphql::Result<bool> {
            Err(map_auth_lifecycle_error(
                ctx,
                crate::AuthLifecycleMutationError::TenantUnavailable,
            ))
        }
    }

    #[tokio::test]
    async fn tenant_admission_failure_is_generic_not_found() {
        let schema = async_graphql::Schema::build(
            TenantAdmissionQuery,
            async_graphql::EmptyMutation,
            async_graphql::EmptySubscription,
        )
        .finish();
        let response = schema.execute("{ admission }").await;
        assert_eq!(response.errors.len(), 1);
        let error = &response.errors[0];
        let code = error.extensions.as_ref().and_then(|ext| ext.get("code"));
        assert_eq!(
            code,
            Some(&async_graphql::Value::String("NOT_FOUND".into()))
        );
        assert_eq!(error.message, "Not found");
    }

    #[test]
    fn oauth_mutation_conflicts_keep_the_conflict_error_code() {
        let error = map_error(AuthAdminMutationError::Conflict(
            "secret changed concurrently".to_string(),
        ))
        .extend();
        let code = error
            .extensions
            .as_ref()
            .and_then(|extensions| extensions.get("code"))
            .cloned()
            .and_then(|value| value.into_json().ok())
            .and_then(|value| value.as_str().map(ToOwned::to_owned));

        assert_eq!(code.as_deref(), Some("CONFLICT"));
    }

    struct LifecycleErrorQuery;

    #[async_graphql::Object]
    impl LifecycleErrorQuery {
        async fn invalid_verification_token(
            &self,
            ctx: &async_graphql::Context<'_>,
        ) -> async_graphql::Result<bool> {
            Err(map_auth_lifecycle_error(
                ctx,
                crate::AuthLifecycleMutationError::InvalidVerificationToken,
            ))
        }

        async fn invalid_invite_token(
            &self,
            ctx: &async_graphql::Context<'_>,
        ) -> async_graphql::Result<bool> {
            Err(map_auth_lifecycle_error(
                ctx,
                crate::AuthLifecycleMutationError::InvalidInviteToken,
            ))
        }

        async fn duplicate_email(
            &self,
            ctx: &async_graphql::Context<'_>,
        ) -> async_graphql::Result<bool> {
            Err(map_auth_lifecycle_error(
                ctx,
                crate::AuthLifecycleMutationError::EmailAlreadyExists,
            ))
        }
    }

    fn lifecycle_error_code(error: &async_graphql::ServerError) -> Option<String> {
        match error.extensions.as_ref()?.get("code")? {
            async_graphql::Value::String(code) => Some(code.clone()),
            _ => None,
        }
    }

    #[tokio::test]
    async fn lifecycle_credential_errors_keep_transport_semantics() {
        let schema = async_graphql::Schema::build(
            LifecycleErrorQuery,
            async_graphql::EmptyMutation,
            async_graphql::EmptySubscription,
        )
        .finish();
        let response = schema
            .execute("{ invalidVerificationToken invalidInviteToken duplicateEmail }")
            .await;

        let codes = response
            .errors
            .iter()
            .map(lifecycle_error_code)
            .collect::<Vec<_>>();
        assert_eq!(
            codes,
            vec![
                Some("UNAUTHENTICATED".to_string()),
                Some("UNAUTHENTICATED".to_string()),
                Some("BAD_USER_INPUT".to_string()),
            ],
        );
    }
}
