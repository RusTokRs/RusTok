use async_graphql::{FieldError, Result};
use rustok_api::{
    AuthContext, AuthPrincipalContext, RequestContext, StoredLocale, graphql::GraphQLError,
};
use sea_orm::{DbBackend, Statement, Value};
use uuid::Uuid;

pub(super) fn prepare_statement(backend: DbBackend, sql: &str, values: Vec<Value>) -> Statement {
    let mut index = 0;
    let rendered = sql
        .chars()
        .map(|character| {
            if character == '?' {
                index += 1;
                match backend {
                    DbBackend::Postgres | DbBackend::MySql => format!("${index}"),
                    _ => format!("?{index}"),
                }
            } else {
                character.to_string()
            }
        })
        .collect::<String>();
    Statement::from_sql_and_values(backend, rendered, values)
}

/// Resolve the host-provided module availability snapshot for a tenant.
/// Hosts that register no provider get `None`: all permissions are treated
/// as platform-core and no grant is ever dormant.
pub(super) async fn availability_snapshot(
    ctx: &async_graphql::Context<'_>,
    tenant_id: Uuid,
) -> Result<Option<crate::PermissionAvailability>> {
    match ctx.data_opt::<super::RbacModuleAvailabilityHandle>() {
        Some(handle) => handle
            .0
            .permission_availability(&tenant_id)
            .await
            .map(Some)
            .map_err(|error| {
                tracing::warn!(%error, "RBAC module availability failed");
                <FieldError as GraphQLError>::internal_error(
                    "RBAC module availability is temporarily unavailable",
                )
            }),
        None => Ok(None),
    }
}

/// Use the host-routed content locale without reducing region/script tags to
/// the enum used for translatable runtime error messages.
pub(super) fn requested_role_locale(
    ctx: &async_graphql::Context<'_>,
) -> std::result::Result<StoredLocale, sea_orm::DbErr> {
    let locale = ctx
        .data_opt::<RequestContext>()
        .map(|request| request.locale.as_str())
        .or_else(|| {
            ctx.data_opt::<rustok_core::i18n::Locale>()
                .map(|locale| locale.as_str())
        });
    crate::control_plane::role_presentation_locale(locale)
}

pub(super) fn require_direct_control_plane_user(
    auth: &AuthContext,
    principal_context: AuthPrincipalContext,
    tenant_id: Uuid,
) -> Result<()> {
    // Keep the typed classification authoritative, and reject a partially
    // populated context rather than admitting a phantom session or user.
    if auth.user_id.is_nil() || auth.session_id.is_nil() {
        return Err(<FieldError as GraphQLError>::unauthenticated());
    }
    let principal = crate::RbacControlPlanePrincipal {
        tenant_id: auth.tenant_id,
        principal_kind: principal_context.kind,
    };
    crate::require_direct_control_plane_user(principal, tenant_id).map_err(|error| {
        let message = error.to_string();
        <FieldError as GraphQLError>::permission_denied(&message)
    })
}

#[cfg(test)]
mod tests {
    use super::require_direct_control_plane_user;
    use rustok_api::{AuthContext, AuthPrincipalContext, AuthPrincipalKind};
    use uuid::Uuid;

    fn auth_context(tenant_id: Uuid) -> AuthContext {
        AuthContext {
            user_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            tenant_id,
            permissions: Vec::new(),
            client_id: None,
            scopes: Vec::new(),
            grant_type: "direct".to_string(),
        }
    }

    #[test]
    fn direct_user_is_allowed_for_matching_tenant() {
        let tenant_id = Uuid::new_v4();
        let auth = auth_context(tenant_id);

        assert!(
            require_direct_control_plane_user(
                &auth,
                AuthPrincipalContext::new(AuthPrincipalKind::DirectUser),
                tenant_id,
            )
            .is_ok()
        );
    }

    #[test]
    fn delegated_and_service_principals_are_denied() {
        for principal_kind in [AuthPrincipalKind::DelegatedUser, AuthPrincipalKind::Service] {
            let auth = auth_context(Uuid::new_v4());

            assert!(
                require_direct_control_plane_user(
                    &auth,
                    AuthPrincipalContext::new(principal_kind),
                    auth.tenant_id,
                )
                .is_err()
            );
        }
    }

    #[test]
    fn direct_principal_requires_non_nil_actor_and_session() {
        for missing_actor in [true, false] {
            let mut auth = auth_context(Uuid::new_v4());
            if missing_actor {
                auth.user_id = Uuid::nil();
            } else {
                auth.session_id = Uuid::nil();
            }
            assert!(
                require_direct_control_plane_user(
                    &auth,
                    AuthPrincipalContext::new(AuthPrincipalKind::DirectUser),
                    auth.tenant_id,
                )
                .is_err()
            );
        }
    }

    #[test]
    fn cross_tenant_context_is_denied() {
        let auth = auth_context(Uuid::new_v4());

        assert!(
            require_direct_control_plane_user(
                &auth,
                AuthPrincipalContext::new(AuthPrincipalKind::DirectUser),
                Uuid::new_v4(),
            )
            .is_err()
        );
    }
}
