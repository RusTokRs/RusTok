use std::sync::Arc;

use async_graphql::{Context, ErrorExtensions, FieldError, Result};
use rustok_api::{AuthContext, AuthPrincipalContext, graphql::GraphQLError};
use rustok_core::events::{TransactionalEventBus, TransactionalEventWriter};
use rustok_modules::{ControlPlaneInfrastructure, ModuleControlPlane, ModuleInstallationError};
use sea_orm::DatabaseConnection;

pub(crate) fn lifecycle_event_writer(
    ctx: &Context<'_>,
) -> Result<Arc<dyn TransactionalEventWriter>> {
    Ok(Arc::new(ctx.data::<TransactionalEventBus>()?.clone()))
}

pub(crate) fn artifact_lifecycle_control_plane(ctx: &Context<'_>) -> Result<ModuleControlPlane> {
    let db = ctx.data::<DatabaseConnection>()?.clone();
    let infrastructure = ControlPlaneInfrastructure::default()
        .with_transactional_event_writer(lifecycle_event_writer(ctx)?);
    Ok(ModuleControlPlane::with_infrastructure(db, infrastructure))
}

pub(crate) async fn serving_authorization(
    ctx: &Context<'_>,
    auth: &AuthContext,
    tenant_id: uuid::Uuid,
) -> Result<rustok_modules::ArtifactServingAuthorization> {
    use crate::services::artifact_security::ArtifactSecurityAuthorizationError;
    let principal = *ctx
        .data::<AuthPrincipalContext>()
        .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
    let runtime = ctx.data::<crate::services::server_runtime_context::ServerRuntimeContext>()?;
    crate::services::artifact_initial_admission::serving_authorization(
        runtime, auth, principal, tenant_id,
    )
    .await
    .map_err(|error| match error {
        ArtifactSecurityAuthorizationError::DirectSessionRequired
        | ArtifactSecurityAuthorizationError::ModulesManageRequired => {
            <FieldError as GraphQLError>::permission_denied(
                "A current direct session with modules:manage is required",
            )
        }
        ArtifactSecurityAuthorizationError::PermissionCheckFailed => {
            <FieldError as GraphQLError>::internal_error(
                "Artifact operator authorization is unavailable",
            )
        }
    })
}

fn conflict(code: &'static str, message: &'static str) -> FieldError {
    FieldError::new(message).extend_with(|_, extensions| {
        extensions.set("code", code);
        extensions.set("retryable_issue", false);
    })
}

/// Maps tenant intent errors without exposing admission or storage internals.
pub(crate) fn map_artifact_tenant_lifecycle_error(error: ModuleInstallationError) -> FieldError {
    match error {
        ModuleInstallationError::OperatorAuthorizationDenied
        | ModuleInstallationError::ServingPolicyDenied => {
            map_artifact_installation_lifecycle_error(error)
        }
        ModuleInstallationError::AdmissionRevisionConflict(_) => conflict(
            "ARTIFACT_TENANT_LIFECYCLE_CONFLICT",
            "Artifact tenant lifecycle command conflicts with the current owner state",
        ),
        _ => {
            <FieldError as GraphQLError>::internal_error("Artifact tenant lifecycle is unavailable")
        }
    }
}

/// Maps scoped installation lifecycle errors without exposing the admitted
/// descriptor, dependency graph, or owner storage details to GraphQL callers.
pub(crate) fn map_artifact_installation_lifecycle_error(
    error: ModuleInstallationError,
) -> FieldError {
    match error {
        ModuleInstallationError::OperatorAuthorizationDenied => {
            <FieldError as GraphQLError>::permission_denied(
                "Current artifact operator authority required",
            )
        }
        ModuleInstallationError::ServingPolicyDenied => conflict(
            "ARTIFACT_SERVING_POLICY_CONFLICT",
            "Current deployment serving approval is missing or stale",
        ),
        ModuleInstallationError::AdmissionRevisionConflict(_) => conflict(
            "ARTIFACT_INSTALLATION_LIFECYCLE_CONFLICT",
            "Artifact installation lifecycle command conflicts with the current owner state",
        ),
        _ => <FieldError as GraphQLError>::internal_error(
            "Artifact installation lifecycle is unavailable",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::{map_artifact_installation_lifecycle_error, map_artifact_tenant_lifecycle_error};
    use async_graphql::ErrorExtensions;
    use rustok_modules::ModuleInstallationError;

    #[test]
    fn installation_revision_conflict_keeps_stable_conflict_contract() {
        let error = map_artifact_installation_lifecycle_error(
            ModuleInstallationError::AdmissionRevisionConflict(
                "database password=secret".to_string(),
            ),
        );

        assert_eq!(
            error.message,
            "Artifact installation lifecycle command conflicts with the current owner state"
        );
        let extended = error.extend();
        let code = extended
            .extensions
            .as_ref()
            .and_then(|extensions| extensions.get("code"))
            .cloned()
            .and_then(|value| value.into_json().ok())
            .and_then(|value| value.as_str().map(ToOwned::to_owned));
        assert_eq!(
            code.as_deref(),
            Some("ARTIFACT_INSTALLATION_LIFECYCLE_CONFLICT")
        );
        assert!(!extended.message.contains("database password=secret"));
    }

    #[test]
    fn installation_storage_errors_are_generic() {
        let error = map_artifact_installation_lifecycle_error(ModuleInstallationError::Store(
            "database password=secret".to_string(),
        ));

        assert_eq!(
            error.message,
            "Artifact installation lifecycle is unavailable"
        );
        assert!(!error.message.contains("database password=secret"));
    }

    #[test]
    fn tenant_lifecycle_preserves_current_operator_and_serving_policy_denial() {
        for error in [
            ModuleInstallationError::OperatorAuthorizationDenied,
            ModuleInstallationError::ServingPolicyDenied,
        ] {
            let matching = match error {
                ModuleInstallationError::OperatorAuthorizationDenied => {
                    ModuleInstallationError::OperatorAuthorizationDenied
                }
                _ => ModuleInstallationError::ServingPolicyDenied,
            };
            let tenant = map_artifact_tenant_lifecycle_error(error);
            let installation = map_artifact_installation_lifecycle_error(matching);
            assert_eq!(tenant.message, installation.message);
            let tenant = tenant.extend();
            let installation = installation.extend();
            assert_eq!(
                tenant
                    .extensions
                    .as_ref()
                    .and_then(|value| value.get("code")),
                installation
                    .extensions
                    .as_ref()
                    .and_then(|value| value.get("code"))
            );
        }
    }

    #[test]
    fn tenant_storage_errors_are_generic() {
        let error = map_artifact_tenant_lifecycle_error(ModuleInstallationError::Outbox(
            "database password=secret".to_string(),
        ));

        assert_eq!(error.message, "Artifact tenant lifecycle is unavailable");
        assert!(!error.message.contains("database password=secret"));
    }
}
