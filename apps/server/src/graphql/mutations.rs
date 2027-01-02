use async_graphql::{Context, ErrorExtensions, FieldError, Json, Object, Result};
use axum::http::StatusCode;
use sea_orm::DatabaseConnection;

use crate::common::RequestContext;
use crate::context::{AuthContext, TenantContext};
use crate::error::Error as ServerError;
use crate::graphql::artifact_lifecycle::{
    artifact_lifecycle_control_plane, lifecycle_event_writer,
    map_artifact_installation_lifecycle_error, map_artifact_tenant_lifecycle_error,
    serving_authorization,
};
use crate::graphql::queries::ensure_modules_read_permission;
use crate::graphql::types::{
    ArtifactActivation, ArtifactDataPurgeReceipt, ArtifactDeactivation,
    ArtifactSettingsPurgeReceipt, ArtifactSettingsRecoveryPointReceipt,
    ArtifactSettingsRestoreReceipt, ArtifactTenantLifecycle, ArtifactUninstall, BuildJob,
    CreateUserInput, DeleteUserPayload, GovernedArtifactTransition, IssueUserInviteInput,
    IssuedUserInvite, ModuleOperationRecoveryPlan, TenantModule, UpdateUserInput, User, UserInvite,
};
use crate::modules::ManifestError;
use crate::services::artifact_purge_recovery_host::{
    ArtifactSettingsRecoveryRuntime, ServerArtifactDataPurgeAuthorizer,
};
use crate::services::artifact_ui::execute_artifact_ui_action as execute_artifact_ui_action_service;
#[cfg(test)]
use crate::services::auth_lifecycle::AuthLifecycleError;
use crate::services::build_event_hub::{
    BuildEventHubPublisher, CompositeBuildEventPublisher, build_event_hub_from_context,
};
use crate::services::event_bus::event_bus_from_context;
#[cfg(test)]
use crate::services::flex_attached_values::{
    FlexAttachedValuesService, PreparedAttachedValuesWrite,
};
use crate::services::module_lifecycle::{
    ModuleLifecycleService, ModuleOperationRecoveryError, ToggleModuleError,
    UpdateModuleSettingsError,
};
use crate::services::platform_composition::{
    PlatformCompositionBuildError, PlatformCompositionBuildService, PlatformCompositionError,
    PlatformCompositionModuleChange, PlatformCompositionModuleMutation,
};
use crate::services::rbac_service::RbacService;
use crate::services::server_runtime_context::ServerRuntimeContext;
use rustok_api::graphql::GraphQLError;
use rustok_api::{AuthPrincipalContext, AuthPrincipalKind, Permission, PortError, PortErrorKind};
use rustok_auth::{
    AuthAdminMutationContext, AuthAdminMutationError, CreateUserCommand, IssueUserInviteCommand,
    UpdateUserCommand, UserAdminMutationRuntime, UserMutationRecord,
};
use rustok_build::{BuildEventPublicationContext, BuildEventScope, EventBusBuildEventPublisher};
use rustok_core::{ModuleRegistry, ModuleRuntimeExtensions, UserRole};
use rustok_modules::{
    ArtifactActivationRequest, ArtifactDeactivationRequest, ArtifactTenantDisableRequest,
    ArtifactTenantEnableRequest, ArtifactUninstallRequest, GovernedArtifactTransitionCommand,
    ModuleCommandContext, ModuleCompositionError, ModuleInstallationScope,
};
use rustok_modules::{
    ArtifactDataError, ArtifactDataPurgeRequest, ArtifactSettingsPurgeRequest,
    ArtifactSettingsRecoveryError, ArtifactSettingsRecoveryPointCreateRequest,
    ArtifactSettingsRestoreRequest,
};
use rustok_rbac::{RbacControlPlanePrincipal, require_direct_control_plane_user};
use std::fmt::Display;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Default)]
pub struct RootMutation;

const TOGGLE_ERR_UNKNOWN_MODULE: &str = "Unknown module";

fn graphql_mutation_internal_error(message: &'static str, error: impl Display) -> FieldError {
    tracing::error!(%error, message, "GraphQL mutation failed");
    <FieldError as GraphQLError>::internal_error(message)
}

fn toggle_err_core_module_cannot_be_disabled(module_slug: &str) -> String {
    format!("Core module cannot be disabled: {module_slug}")
}

fn toggle_err_missing_dependencies(missing: &str) -> String {
    format!("Missing module dependencies: {missing}")
}

fn toggle_err_incompatible_dependencies(incompatible: &str) -> String {
    format!("Module dependencies with incompatible versions: {incompatible}")
}

fn toggle_err_has_dependents(dependents: &str) -> String {
    format!("Module is required by: {dependents}")
}

fn toggle_err_hook_failed(_reason: &str) -> String {
    "Module lifecycle hook failed".to_string()
}

#[cfg(test)]
fn map_custom_field_error(error: rustok_core::field_schema::FlexError) -> FieldError {
    match error {
        rustok_core::field_schema::FlexError::ValidationFailed(errors) => {
            let messages: Vec<String> = errors
                .iter()
                .map(|e| format!("{}: {}", e.field_key, e.message))
                .collect();
            FieldError::new(format!(
                "Custom field validation failed: {}",
                messages.join("; ")
            ))
            .extend_with(|_, ext| {
                ext.set("code", "CUSTOM_FIELD_VALIDATION_FAILED");
                if let Ok(v) = serde_json::to_value(&errors)
                    && let Ok(gql_value) = async_graphql::Value::from_json(v)
                {
                    ext.set("fields", gql_value);
                }
            })
        }
        other => graphql_mutation_internal_error("Module composition is unavailable", other),
    }
}

pub(crate) fn effective_request_locale(ctx: &Context<'_>, tenant: &TenantContext) -> String {
    ctx.data_opt::<RequestContext>()
        .map(|request| request.locale.clone())
        .unwrap_or_else(|| tenant.default_locale.clone())
}

#[cfg(test)]
async fn prepare_user_custom_fields_write(
    db: &sea_orm::DatabaseConnection,
    tenant_id: uuid::Uuid,
    locale: &str,
    entity_id: Option<Uuid>,
    existing_metadata: Option<&serde_json::Value>,
    custom_fields: Option<serde_json::Value>,
) -> Result<PreparedAttachedValuesWrite> {
    let prepared = match (entity_id, existing_metadata) {
        (Some(entity_id), Some(existing_metadata)) => {
            FlexAttachedValuesService::prepare_update(
                db,
                tenant_id,
                "user",
                entity_id,
                locale,
                existing_metadata,
                custom_fields,
            )
            .await
        }
        _ => {
            FlexAttachedValuesService::prepare_create(db, tenant_id, "user", locale, custom_fields)
                .await
        }
    };

    prepared.map_err(map_custom_field_error)
}

#[cfg(test)]
async fn validate_custom_fields(
    db: &sea_orm::DatabaseConnection,
    tenant_id: uuid::Uuid,
    custom_fields: Option<serde_json::Value>,
) -> Result<Option<serde_json::Value>> {
    Ok(prepare_user_custom_fields_write(
        db,
        tenant_id,
        rustok_api::PLATFORM_FALLBACK_LOCALE,
        None,
        None,
        custom_fields,
    )
    .await?
    .metadata)
}

#[cfg(test)]
fn map_create_user_error(err: AuthLifecycleError) -> FieldError {
    match err {
        AuthLifecycleError::EmailAlreadyExists => {
            FieldError::new("User with this email already exists")
        }
        _ => <FieldError as GraphQLError>::internal_error("Failed to create user"),
    }
}

pub(crate) fn user_mutation_runtime(ctx: &Context<'_>) -> Result<UserAdminMutationRuntime> {
    ctx.data::<Arc<ModuleRuntimeExtensions>>()?
        .get::<UserAdminMutationRuntime>()
        .cloned()
        .ok_or_else(|| {
            <FieldError as GraphQLError>::internal_error(
                "UserAdminMutationRuntime is not registered; initialize shared host runtime providers",
            )
        })
}

pub(crate) fn map_user_mutation_error(error: AuthAdminMutationError) -> FieldError {
    match error {
        AuthAdminMutationError::Unauthorized => <FieldError as GraphQLError>::unauthenticated(),
        AuthAdminMutationError::Forbidden(message) => {
            <FieldError as GraphQLError>::permission_denied(&message)
        }
        AuthAdminMutationError::Validation(message) | AuthAdminMutationError::Conflict(message) => {
            <FieldError as GraphQLError>::bad_user_input(&message)
        }
        AuthAdminMutationError::CustomFieldsValidation(fields) => {
            FieldError::new("Custom field validation failed").extend_with(|_, ext| {
                ext.set("code", "CUSTOM_FIELD_VALIDATION_FAILED");
                if let Ok(value) = async_graphql::Value::from_json(fields) {
                    ext.set("fields", value);
                }
            })
        }
        AuthAdminMutationError::NotFound(message) => {
            <FieldError as GraphQLError>::not_found(&message)
        }
        AuthAdminMutationError::Internal(message) => {
            graphql_mutation_internal_error("User mutation failed", message)
        }
    }
}

// Non-internal creation failures are returned before a successful commit.
// Internal failures include uncertain commit acknowledgement.
fn map_user_creation_error(error: AuthAdminMutationError) -> FieldError {
    let rejected = matches!(
        &error,
        AuthAdminMutationError::Unauthorized
            | AuthAdminMutationError::Forbidden(_)
            | AuthAdminMutationError::Validation(_)
            | AuthAdminMutationError::CustomFieldsValidation(_)
            | AuthAdminMutationError::NotFound(_)
            | AuthAdminMutationError::Conflict(_)
    );
    let mapped = map_user_mutation_error(error);
    if rejected {
        mapped.extend_with(|_, extensions| extensions.set("outcome", "rejected"))
    } else {
        mapped
    }
}

pub(crate) fn user_mutation_context(
    ctx: &Context<'_>,
    auth: &AuthContext,
    tenant: &TenantContext,
    locale: String,
) -> Result<AuthAdminMutationContext> {
    rustok_auth::require_auth_admin_tenant_match(auth.tenant_id, tenant.id)
        .map_err(map_user_mutation_error)?;
    let principal = ctx
        .data::<rustok_api::AuthPrincipalContext>()
        .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
    let extensions = ctx.data::<Arc<ModuleRuntimeExtensions>>()?;
    let resolver = extensions
        .get::<rustok_auth::AuthAdminCredentialResolverHandle>()
        .ok_or_else(|| {
            <FieldError as GraphQLError>::internal_error(
                "Auth admin credential resolver is unavailable",
            )
        })?;
    resolver
        .0
        .bind(
            rustok_auth::AdminCredentialRequest {
                tenant_id: auth.tenant_id,
                user_id: auth.user_id,
                session_id: auth.session_id,
                client_id: auth.client_id,
                grant_type: &auth.grant_type,
                scopes: &auth.scopes,
            },
            principal.kind,
            Some(locale),
        )
        .map_err(map_user_mutation_error)
}

fn user_from_mutation_record(record: UserMutationRecord) -> User {
    User {
        id: record.id,
        email: record.email,
        name: record.name,
        status: record.status,
        created_at: record.created_at.to_rfc3339(),
        tenant_id: record.tenant_id,
        metadata: record.metadata,
        mutation_projection: Some((record.role, record.tenant_name)),
    }
}

fn map_manifest_error(err: ManifestError) -> FieldError {
    match err {
        ManifestError::UnknownModule(_)
        | ManifestError::ModuleAlreadyInstalled(_)
        | ManifestError::ModuleNotInstalled(_)
        | ManifestError::RequiredModule(_)
        | ManifestError::HasDependents { .. }
        | ManifestError::MissingDependencies { .. }
        | ManifestError::UnknownDefaultEnabled(_)
        | ManifestError::VersionUnchanged(_, _)
        | ManifestError::InvalidVersion
        | ManifestError::MissingModulePackageVersion(_)
        | ManifestError::RequestedModuleVersionUnavailable { .. }
        | ManifestError::DeploymentCoRequisite(_)
        | ManifestError::InvalidBuildSurface(_)
        | ManifestError::MissingInRegistry(_)
        | ManifestError::UnexpectedInRegistry(_)
        | ManifestError::RequiredMismatch(_)
        | ManifestError::DependencyMismatch(_)
        | ManifestError::ModulePackageSlugMismatch { .. }
        | ManifestError::InvalidModuleVersion { .. }
        | ManifestError::InvalidModuleDependency { .. }
        | ManifestError::InvalidModuleConflict { .. }
        | ManifestError::InvalidDependencyVersionReq { .. }
        | ManifestError::MissingDependencyVersion { .. }
        | ManifestError::IncompatibleDependencyVersion { .. }
        | ManifestError::ConflictingModule { .. }
        | ManifestError::IncompatibleRustokVersion { .. }
        | ManifestError::InvalidModuleOwnership { .. }
        | ManifestError::InvalidModuleTrustLevel { .. }
        | ManifestError::InvalidModuleUiClassification { .. }
        | ManifestError::InvalidModuleAdminSurface { .. }
        | ManifestError::ConflictingModuleAdminSurface { .. }
        | ManifestError::InvalidModuleSettingKey { .. }
        | ManifestError::InvalidModuleSettingSchema { .. }
        | ManifestError::InvalidModuleSettingValue { .. }
        | ManifestError::InvalidModuleMarketplaceMetadata { .. }
        | ManifestError::InvalidModuleUiWiring { .. }
        | ManifestError::InvalidModuleHttpWiring { .. } => {
            <FieldError as GraphQLError>::bad_user_input(&err.to_string())
        }
        ManifestError::MissingModulePackageManifest { .. }
        | ManifestError::Read { .. }
        | ManifestError::Parse { .. }
        | ManifestError::Write { .. }
        | ManifestError::ModulePackageRead { .. }
        | ManifestError::ModulePackageParse { .. } => {
            // Filesystem paths and parser details stay in server logs; the
            // client only learns that the manifest operation failed.
            graphql_mutation_internal_error("Module manifest operation failed", &err)
        }
    }
}

pub(crate) async fn ensure_modules_manage_permission(
    ctx: &Context<'_>,
) -> Result<(AuthContext, TenantContext)> {
    super::module_security::require_module_authority(
        ctx,
        super::module_security::ModuleAuthority::Manage,
    )
    .await?;
    let auth = ctx.data::<AuthContext>()?.clone();
    let tenant = ctx.data::<TenantContext>()?.clone();

    Ok((auth, tenant))
}

/// Platform-native composition changes have global effect. They are therefore
/// available only to a direct SuperAdmin authenticated for the current tenant;
/// ordinary tenant `modules:manage` permission is intentionally insufficient.
pub(super) async fn ensure_platform_composition_operator(ctx: &Context<'_>) -> Result<AuthContext> {
    let (auth, tenant) = ensure_modules_manage_permission(ctx).await?;
    let principal_context = *ctx
        .data::<AuthPrincipalContext>()
        .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
    let db = ctx.data::<DatabaseConnection>()?;
    let role = RbacService::get_user_role(db, &tenant.id, &auth.user_id)
        .await
        .map_err(|error| graphql_mutation_internal_error("GraphQL mutation failed", error))?;
    require_platform_composition_operator(&auth, principal_context, tenant.id, role)?;

    Ok(auth)
}

fn require_platform_composition_operator(
    auth: &AuthContext,
    principal_context: AuthPrincipalContext,
    tenant_id: Uuid,
    role: UserRole,
) -> Result<()> {
    let principal = RbacControlPlanePrincipal {
        tenant_id: auth.tenant_id,
        principal_kind: principal_context.kind,
    };
    require_direct_control_plane_user(principal, tenant_id).map_err(|error| {
        <FieldError as GraphQLError>::permission_denied(&format!(
            "Platform composition requires a direct SuperAdmin: {error}"
        ))
    })?;
    if role != UserRole::SuperAdmin {
        return Err(<FieldError as GraphQLError>::permission_denied(
            "Platform composition requires the SuperAdmin role",
        ));
    }
    if AuthPrincipalKind::from_authenticated_facts(
        &auth.grant_type,
        auth.client_id,
        auth.session_id,
    ) != Some(AuthPrincipalKind::DirectUser)
    {
        return Err(<FieldError as GraphQLError>::permission_denied(
            "Platform composition requires a direct SuperAdmin",
        ));
    }
    if !rustok_api::has_effective_permission(&auth.permissions, &Permission::MODULES_MANAGE) {
        return Err(<FieldError as GraphQLError>::permission_denied(
            "Permission denied: modules:manage required",
        ));
    }
    Ok(())
}

pub(crate) fn artifact_lifecycle_expected_revision(
    installation_id: Uuid,
    expected_revision: i64,
    reason: &str,
    idempotency_key: Uuid,
) -> Result<u64> {
    if installation_id.is_nil() || idempotency_key.is_nil() || expected_revision <= 0 {
        return Err(<FieldError as GraphQLError>::bad_user_input(
            "Artifact lifecycle requires non-nil installation and idempotency identities plus a positive expected revision",
        ));
    }
    if reason.trim().is_empty() {
        return Err(<FieldError as GraphQLError>::bad_user_input(
            "Artifact lifecycle requires a non-empty reason",
        ));
    }
    u64::try_from(expected_revision).map_err(|_| {
        <FieldError as GraphQLError>::bad_user_input(
            "Artifact lifecycle revision is outside the supported range",
        )
    })
}

pub(crate) fn artifact_lifecycle_revision(revision: u64) -> Result<i64> {
    i64::try_from(revision).map_err(|_| {
        <FieldError as GraphQLError>::internal_error(
            "Artifact lifecycle revision is outside the GraphQL range",
        )
    })
}

pub(crate) fn tenant_artifact_scope(tenant_id: Uuid) -> ModuleInstallationScope {
    ModuleInstallationScope::Tenant { tenant_id }
}

/// The GraphQL adapter preserves the active distributed trace when one exists.
/// A deterministic local root is retained for deployments that have not yet
/// installed a tracing subscriber, so every durable owner command remains
/// traceable and idempotent without a transport-specific fallback DTO.
pub(crate) fn module_command_context(
    actor_id: Uuid,
    tenant_id: Option<Uuid>,
    idempotency_key: Uuid,
) -> ModuleCommandContext {
    let trace_id = rustok_telemetry::current_trace_id()
        .filter(|trace_id| !trace_id.trim().is_empty())
        .unwrap_or_else(|| format!("graphql:{idempotency_key}"));
    ModuleCommandContext {
        actor_id,
        tenant_id,
        trace_id,
        correlation_id: idempotency_key,
        idempotency_key,
    }
}

async fn request_module_composition_build(
    runtime_ctx: &ServerRuntimeContext,
    registry: &ModuleRegistry,
    mutation: PlatformCompositionModuleMutation,
) -> Result<BuildJob> {
    let event_publisher = Arc::new(CompositeBuildEventPublisher::new(vec![
        Arc::new(BuildEventHubPublisher::new(build_event_hub_from_context(
            runtime_ctx,
        ))),
        Arc::new(EventBusBuildEventPublisher::new(
            event_bus_from_context(runtime_ctx),
            BuildEventScope::Platform,
            BuildEventPublicationContext {
                actor_id: mutation.context.actor_id,
                correlation_id: mutation.context.correlation_id,
                trace_id: mutation.context.trace_id.clone(),
            },
        )),
    ]));

    let result = PlatformCompositionBuildService::apply_module_mutation_and_request_build(
        runtime_ctx.db(),
        event_publisher,
        registry,
        mutation,
    )
    .await
    .map_err(map_platform_composition_build_error)?;

    Ok(BuildJob::from_snapshot(&rustok_build::build_snapshot(
        &result.build,
    )))
}

fn map_platform_composition_build_error(error: PlatformCompositionBuildError) -> FieldError {
    match error {
        PlatformCompositionBuildError::Composition(error) => map_platform_composition_error(error),
        PlatformCompositionBuildError::Build(error) => {
            graphql_mutation_internal_error("Module composition build is unavailable", error)
        }
    }
}

fn map_toggle_module_error(error: ToggleModuleError) -> FieldError {
    match error {
        ToggleModuleError::TenantGrantDenied => <FieldError as GraphQLError>::permission_denied(
            "The tenant has no grant for this native module",
        ),
        ToggleModuleError::InvalidCommandIdentity => <FieldError as GraphQLError>::bad_user_input(
            "Module lifecycle command identity is invalid",
        ),
        ToggleModuleError::InvalidCommandContext => <FieldError as GraphQLError>::bad_user_input(
            "Module lifecycle command context is invalid",
        ),
        ToggleModuleError::InvalidModuleSlug(_) => <FieldError as GraphQLError>::bad_user_input(
            "Module slug is invalid",
        ),
        ToggleModuleError::IdempotencyConflict => {
            FieldError::new("Module lifecycle idempotency key was reused for a different command")
                .extend_with(|_, ext| {
                    ext.set("code", "IDEMPOTENCY_CONFLICT");
                    ext.set("retryable_issue", false);
                })
        }
        ToggleModuleError::RevisionConflict { expected, current } => FieldError::new(format!(
            "Module lifecycle changed since revision {expected}; current revision is {current}",
        ))
        .extend_with(|_, ext| {
            ext.set("code", "REVISION_CONFLICT");
            ext.set("retryable_issue", false);
            ext.set("expected_revision", expected);
            ext.set("current_revision", current);
        }),
        ToggleModuleError::OperationInProgress => {
            FieldError::new("A module lifecycle operation is already active")
                .extend_with(|_, ext| {
                    ext.set("code", "MODULE_LIFECYCLE_OPERATION_IN_PROGRESS");
                    ext.set("retryable_issue", false);
                })
        }
        ToggleModuleError::OperationOrphaned { operation_id } => FieldError::new(
            "Module lifecycle operation was orphaned; external effects require investigation before any new command",
        )
        .extend_with(move |_, ext| {
            ext.set("code", "MODULE_LIFECYCLE_OPERATION_ORPHANED");
            ext.set("retryable_issue", false);
            ext.set("operation_issue", "orphaned");
            ext.set("operation_id", operation_id.to_string());
        }),
        ToggleModuleError::ClaimLost => {
            FieldError::new("Module lifecycle claim was lost; reload the current module state")
                .extend_with(|_, ext| {
                    ext.set("code", "MODULE_LIFECYCLE_CLAIM_LOST");
                    ext.set("retryable_issue", false);
                })
        }
        ToggleModuleError::UnknownModule => {
            <FieldError as GraphQLError>::bad_user_input(TOGGLE_ERR_UNKNOWN_MODULE)
        }
        ToggleModuleError::CoreModuleCannotBeDisabled(module_slug) => {
            <FieldError as GraphQLError>::bad_user_input(
                &toggle_err_core_module_cannot_be_disabled(&module_slug),
            )
        }
        ToggleModuleError::MissingDependencies(missing) => {
            <FieldError as GraphQLError>::bad_user_input(&toggle_err_missing_dependencies(&missing))
        }
        ToggleModuleError::IncompatibleDependencies(incompatible) => {
            <FieldError as GraphQLError>::bad_user_input(
                &toggle_err_incompatible_dependencies(&incompatible),
            )
        }
        ToggleModuleError::HasDependents(dependents) => {
            <FieldError as GraphQLError>::bad_user_input(&toggle_err_has_dependents(&dependents))
        }
        ToggleModuleError::Database(_) => {
            <FieldError as GraphQLError>::internal_error("Internal server error")
        }
        ToggleModuleError::PreHookFailed(err) => {
            tracing::error!(%err, "module pre-hook failed in GraphQL mutation");
            FieldError::new(toggle_err_hook_failed(&err))
                .extend_with(|_, ext| {
                    ext.set("code", "MODULE_HOOK_FAILED");
                    ext.set("retryable_issue", false);
                    ext.set("operation_issue", "pre_hook_failed");
                })
        }
        ToggleModuleError::PostHookFailed(err) => {
            tracing::error!(%err, "module post-hook failed in GraphQL mutation");
            FieldError::new(toggle_err_hook_failed(&err))
                .extend_with(|_, ext| {
                    ext.set("code", "MODULE_HOOK_FAILED");
                    ext.set("retryable_issue", false);
                    ext.set("operation_issue", "post_hook_failed");
                })
        }
        ToggleModuleError::Policy(_) => {
            <FieldError as GraphQLError>::internal_error("Internal server error")
        }
        ToggleModuleError::Manifest(err) => map_manifest_error(err),
        ToggleModuleError::SettingsSchemaUnavailable(_) => module_settings_schema_unavailable(),
        ToggleModuleError::SettingsMigrationRequired {
            module_slug,
            reason,
        } => <FieldError as GraphQLError>::bad_user_input(&format!(
            "Module '{module_slug}' cannot be enabled: settings migration is required: {reason}"
        )),
    }
}

pub(super) fn module_settings_schema_unavailable() -> FieldError {
    tracing::error!("compiled module settings schema is unavailable");
    FieldError::new(
        "Module settings schema is unavailable. Deploy a build with valid module metadata before retrying.",
    )
    .extend_with(|_, ext| {
        ext.set("code", "MODULE_SETTINGS_SCHEMA_UNAVAILABLE");
        ext.set("retryable_issue", true);
    })
}

pub(super) fn module_settings_rollout_in_progress() -> FieldError {
    FieldError::new("Module settings writes are paused during the distribution update. Retry after it converges.")
        .extend_with(|_, ext| {
            ext.set("code", "MODULE_SETTINGS_ROLLOUT_IN_PROGRESS");
            ext.set("retryable_issue", true);
        })
}

fn map_module_operation_recovery_error(error: ModuleOperationRecoveryError) -> FieldError {
    match error {
        ModuleOperationRecoveryError::OperationNotFound => {
            <FieldError as GraphQLError>::bad_user_input("Module operation not found")
        }
        ModuleOperationRecoveryError::InvalidCommandIdentity => {
            <FieldError as GraphQLError>::bad_user_input(
                "Module recovery command identity is invalid",
            )
        }
        ModuleOperationRecoveryError::InvalidCommandContext => {
            <FieldError as GraphQLError>::bad_user_input(
                "Module operation command context is invalid",
            )
        }
        ModuleOperationRecoveryError::NotRetryable(reason) => {
            tracing::error!(%reason, "module operation recovery is not retryable");
            let message = match reason.as_str() {
                "hook_settings_changed" => "Module settings changed after the failed hook; investigate before recovery",
                "hook_settings_evidence_unavailable" => "The original hook settings cannot be verified; investigate before recovery",
                "hook_identity_and_quiescence_unverified" => "Automatic recovery is unavailable until the original hook identity and termination of external effects are verified",
                "release_transition_unresolved" => "A module release transition is unresolved; finish or recover it before retrying the hook",
                _ => "Module operation is not retryable",
            };
            FieldError::new(message).extend_with(|_, ext| {
                    ext.set("code", "MODULE_OPERATION_NOT_RETRYABLE");
                    ext.set("retryable_issue", false);
                })
        }
        ModuleOperationRecoveryError::StateMismatch {
            requested_enabled,
            current_enabled,
        } => FieldError::new(format!(
            "Module operation state mismatch: requested enabled={requested_enabled}, current enabled={current_enabled}"
        ))
        .extend_with(|_, ext| {
            ext.set("code", "MODULE_OPERATION_STATE_MISMATCH");
            ext.set("retryable_issue", false);
        }),
        ModuleOperationRecoveryError::PostHookFailed(err) => {
            tracing::error!(%err, "module post-hook recovery failed in GraphQL mutation");
            FieldError::new("Module hook failed").extend_with(|_, ext| {
                    ext.set("code", "MODULE_HOOK_FAILED");
                    ext.set("retryable_issue", false);
                    ext.set("operation_issue", "post_hook_failed");
                })
        }
        ModuleOperationRecoveryError::IdempotencyConflict => FieldError::new(
            "Module operation idempotency key was reused for a different command",
        )
        .extend_with(|_, ext| {
            ext.set("code", "IDEMPOTENCY_CONFLICT");
            ext.set("retryable_issue", false);
        }),
        ModuleOperationRecoveryError::RevisionConflict { expected, current } => FieldError::new(
            format!(
                "Module lifecycle changed since revision {expected}; current revision is {current}",
            ),
        )
        .extend_with(|_, ext| {
            ext.set("code", "REVISION_CONFLICT");
            ext.set("retryable_issue", false);
            ext.set("expected_revision", expected);
            ext.set("current_revision", current);
        }),
        ModuleOperationRecoveryError::OperationInProgress => {
            FieldError::new("A module lifecycle operation is already active")
                .extend_with(|_, ext| {
                    ext.set("code", "MODULE_LIFECYCLE_OPERATION_IN_PROGRESS");
                    ext.set("retryable_issue", false);
                })
        }
        ModuleOperationRecoveryError::ClaimLost => {
            FieldError::new("Module lifecycle claim was lost; reload the current module state")
                .extend_with(|_, ext| {
                    ext.set("code", "MODULE_LIFECYCLE_CLAIM_LOST");
                    ext.set("retryable_issue", false);
                })
        }
        ModuleOperationRecoveryError::Database(err) => {
            graphql_mutation_internal_error("Module operation recovery is unavailable", err)
        }
        ModuleOperationRecoveryError::Policy(err) => {
            graphql_mutation_internal_error("Module operation recovery policy is unavailable", err)
        }
        ModuleOperationRecoveryError::Toggle(err) => map_toggle_module_error(err),
    }
}

pub(super) fn map_platform_composition_error(error: PlatformCompositionError) -> FieldError {
    match error {
        PlatformCompositionError::RevisionConflict { expected, current }
        | PlatformCompositionError::Owner(ModuleCompositionError::RevisionConflict {
            expected,
            current,
        }) => <FieldError as GraphQLError>::bad_user_input(&format!(
            "Platform composition revision conflict: expected {expected}, current {current}"
        )),
        PlatformCompositionError::Owner(ModuleCompositionError::OperationReceipt(error)) => {
            map_composition_operation_receipt_error(error)
        }
        other @ (PlatformCompositionError::Owner(
            ModuleCompositionError::InvalidExpectedRevision,
        )
        | PlatformCompositionError::Owner(ModuleCompositionError::InvalidOperationScope)) => {
            <FieldError as GraphQLError>::bad_user_input(&other.to_string())
        }
        PlatformCompositionError::Manifest(error) => map_manifest_error(error),
        other => graphql_mutation_internal_error("Module composition is unavailable", other),
    }
}

fn map_composition_operation_receipt_error(error: PortError) -> FieldError {
    match error.kind {
        PortErrorKind::Validation | PortErrorKind::Conflict => {
            <FieldError as GraphQLError>::bad_user_input(&error.message)
        }
        PortErrorKind::NotFound => <FieldError as GraphQLError>::not_found(&error.message),
        PortErrorKind::Forbidden => <FieldError as GraphQLError>::permission_denied(&error.message),
        PortErrorKind::Unavailable | PortErrorKind::Timeout => {
            <FieldError as GraphQLError>::internal_error(
                "Module composition service is temporarily unavailable",
            )
        }
        PortErrorKind::InvariantViolation => <FieldError as GraphQLError>::internal_error(
            "Module composition operation requires operator review",
        ),
    }
}

fn map_artifact_ui_action_error(error: ServerError) -> FieldError {
    match error {
        ServerError::NotFound => {
            <FieldError as GraphQLError>::not_found("Artifact UI action is unavailable")
        }
        ServerError::BadRequest(_) | ServerError::Validation(_) => {
            <FieldError as GraphQLError>::bad_user_input("Artifact UI action input is invalid")
        }
        ServerError::Http(error) if error.status == StatusCode::FORBIDDEN => {
            <FieldError as GraphQLError>::permission_denied(
                "Permission denied for artifact UI action",
            )
        }
        ServerError::Http(error) if error.status == StatusCode::CONFLICT => {
            FieldError::new("Artifact UI action conflicts with the current operation state")
                .extend_with(|_, extensions| {
                    extensions.set("code", "ARTIFACT_UI_ACTION_CONFLICT");
                    extensions.set("retryable_issue", false);
                })
        }
        ServerError::Http(error)
            if error.status == StatusCode::PAYLOAD_TOO_LARGE
                || error.status == StatusCode::UNSUPPORTED_MEDIA_TYPE =>
        {
            <FieldError as GraphQLError>::bad_user_input("Artifact UI action input is invalid")
        }
        error => {
            tracing::error!(%error, "artifact UI action GraphQL mutation failed");
            <FieldError as GraphQLError>::internal_error("Artifact UI action is unavailable")
        }
    }
}

fn artifact_settings_recovery_runtime<'a>(
    ctx: &Context<'a>,
) -> Result<&'a ArtifactSettingsRecoveryRuntime> {
    ctx.data::<ArtifactSettingsRecoveryRuntime>().map_err(|_| {
        <FieldError as GraphQLError>::internal_error("Artifact settings recovery is unavailable")
    })
}

pub(crate) fn map_artifact_settings_recovery_error(
    err: ArtifactSettingsRecoveryError,
) -> FieldError {
    match err {
        ArtifactSettingsRecoveryError::PolicyDenied => {
            <FieldError as GraphQLError>::permission_denied(
                "Policy denied artifact settings recovery operation",
            )
        }
        ArtifactSettingsRecoveryError::RecoveryUnavailable
        | ArtifactSettingsRecoveryError::InstallationUnavailable
        | ArtifactSettingsRecoveryError::SettingsUnavailable => {
            <FieldError as GraphQLError>::not_found(
                "Requested artifact recovery resource not found",
            )
        }
        ArtifactSettingsRecoveryError::RecoveryPrecondition
        | ArtifactSettingsRecoveryError::PurgePrecondition
        | ArtifactSettingsRecoveryError::RestorePrecondition
        | ArtifactSettingsRecoveryError::RetentionPrecondition
        | ArtifactSettingsRecoveryError::RewrapPrecondition => {
            <FieldError as GraphQLError>::bad_user_input(&format!(
                "Recovery precondition failed: {err}"
            ))
        }
        ArtifactSettingsRecoveryError::IdempotencyConflict => {
            <FieldError as GraphQLError>::bad_user_input("Idempotency key conflict")
        }
        ArtifactSettingsRecoveryError::CiphertextIntegrity => {
            <FieldError as GraphQLError>::bad_user_input("Ciphertext integrity verification failed")
        }
        other => {
            tracing::error!(error = %other, "Artifact settings recovery operation failed");
            <FieldError as GraphQLError>::internal_error(
                "Artifact settings recovery is unavailable",
            )
        }
    }
}

pub(crate) fn map_artifact_data_purge_error(err: ArtifactDataError) -> FieldError {
    match err {
        ArtifactDataError::PurgePrecondition | ArtifactDataError::NamespaceHeld => {
            <FieldError as GraphQLError>::bad_user_input(
                "Data purge preconditions are not satisfied",
            )
        }
        ArtifactDataError::NamespacePurged => {
            <FieldError as GraphQLError>::bad_user_input("Data namespace has already been purged")
        }
        ArtifactDataError::PolicyDenied => <FieldError as GraphQLError>::permission_denied(
            "Artifact data purge policy denied the operation",
        ),
        ArtifactDataError::IdempotencyConflict => {
            <FieldError as GraphQLError>::bad_user_input("Idempotency key conflict")
        }
        ArtifactDataError::InvalidScope | ArtifactDataError::InvalidIdempotencyKey => {
            <FieldError as GraphQLError>::bad_user_input("Artifact data purge command is invalid")
        }
        ArtifactDataError::RevisionConflict => <FieldError as GraphQLError>::bad_user_input(
            "Artifact data namespace revision conflict",
        ),
        other => {
            tracing::error!(error = %other, "Artifact data purge operation failed");
            <FieldError as GraphQLError>::internal_error("Artifact data purge is unavailable")
        }
    }
}

#[Object]
impl RootMutation {
    async fn create_user(&self, ctx: &Context<'_>, input: CreateUserInput) -> Result<User> {
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let tenant = ctx.data::<TenantContext>()?;
        let locale = effective_request_locale(ctx, tenant);
        user_mutation_runtime(ctx)?
            .port()
            .create_user(
                &user_mutation_context(ctx, auth, tenant, locale)?,
                CreateUserCommand {
                    email: input.email,
                    password: input.password,
                    name: input.name,
                    role_target: input.role_target.map(Into::into),
                    status: input
                        .status
                        .map(|status| rustok_core::UserStatus::from(status).to_string()),
                    custom_fields: input.custom_fields,
                },
            )
            .await
            .map(user_from_mutation_record)
            .map_err(map_user_creation_error)
    }

    async fn issue_user_invite(
        &self,
        ctx: &Context<'_>,
        input: IssueUserInviteInput,
    ) -> Result<IssuedUserInvite> {
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let tenant = ctx.data::<TenantContext>()?;
        let locale = effective_request_locale(ctx, tenant);
        let issued = user_mutation_runtime(ctx)?
            .port()
            .issue_user_invite(
                &user_mutation_context(ctx, auth, tenant, locale)?,
                IssueUserInviteCommand {
                    email: input.email,
                    role: input.role,
                    role_target: input.role_target.map(Into::into),
                },
            )
            .await
            .map_err(map_user_mutation_error)?;
        Ok(IssuedUserInvite {
            invite: issued.invite.into(),
            token: issued.token,
        })
    }

    async fn revoke_user_invite(&self, ctx: &Context<'_>, id: uuid::Uuid) -> Result<UserInvite> {
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let tenant = ctx.data::<TenantContext>()?;
        let locale = effective_request_locale(ctx, tenant);
        user_mutation_runtime(ctx)?
            .port()
            .revoke_user_invite(&user_mutation_context(ctx, auth, tenant, locale)?, id)
            .await
            .map(UserInvite::from)
            .map_err(map_user_mutation_error)
    }

    async fn update_user(
        &self,
        ctx: &Context<'_>,
        id: uuid::Uuid,
        input: UpdateUserInput,
    ) -> Result<User> {
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let tenant = ctx.data::<TenantContext>()?;
        let locale = effective_request_locale(ctx, tenant);
        let command = input
            .into_command(id)
            .map_err(<FieldError as GraphQLError>::bad_user_input)?;
        user_mutation_runtime(ctx)?
            .port()
            .update_user(&user_mutation_context(ctx, auth, tenant, locale)?, command)
            .await
            .map(user_from_mutation_record)
            .map_err(map_user_mutation_error)
    }

    async fn disable_user(&self, ctx: &Context<'_>, id: uuid::Uuid) -> Result<User> {
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let tenant = ctx.data::<TenantContext>()?;
        let locale = effective_request_locale(ctx, tenant);
        user_mutation_runtime(ctx)?
            .port()
            .update_user(
                &user_mutation_context(ctx, auth, tenant, locale)?,
                UpdateUserCommand {
                    id,
                    email: None,
                    password: None,
                    name: None,
                    role_target: None,
                    status: Some(rustok_core::UserStatus::Inactive.to_string()),
                    custom_fields: None,
                },
            )
            .await
            .map(user_from_mutation_record)
            .map_err(map_user_mutation_error)
    }

    #[graphql(deprecation = "Accounts are deactivated, not erased; use disableUser")]
    async fn delete_user(&self, ctx: &Context<'_>, id: uuid::Uuid) -> Result<DeleteUserPayload> {
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let tenant = ctx.data::<TenantContext>()?;
        let locale = effective_request_locale(ctx, tenant);
        user_mutation_runtime(ctx)?
            .port()
            .delete_user(&user_mutation_context(ctx, auth, tenant, locale)?, id)
            .await
            .map_err(map_user_mutation_error)?;
        Ok(DeleteUserPayload { success: true })
    }

    async fn install_module(
        &self,
        ctx: &Context<'_>,
        slug: String,
        version: String,
        expected_revision: i64,
        idempotency_key: Uuid,
    ) -> Result<BuildJob> {
        let auth = ensure_platform_composition_operator(ctx).await?;
        if idempotency_key.is_nil() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Module lifecycle idempotency key must not be nil",
            ));
        }
        if expected_revision < 0 {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Static module lifecycle revision must not be negative",
            ));
        }
        let slug = slug.trim().to_string();
        if slug.is_empty() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Module slug must not be empty",
            ));
        }
        let version = version.trim().to_string();
        if version.is_empty() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Module version must not be empty",
            ));
        }
        let runtime_ctx = ctx.data::<ServerRuntimeContext>()?;
        let registry = ctx.data::<ModuleRegistry>()?;

        request_module_composition_build(
            runtime_ctx,
            registry,
            PlatformCompositionModuleMutation {
                context: module_command_context(auth.user_id, None, idempotency_key),
                expected_revision,
                change: PlatformCompositionModuleChange::Install {
                    module_slug: slug,
                    version,
                },
            },
        )
        .await
    }

    async fn uninstall_module(
        &self,
        ctx: &Context<'_>,
        slug: String,
        expected_revision: i64,
        idempotency_key: Uuid,
    ) -> Result<BuildJob> {
        let auth = ensure_platform_composition_operator(ctx).await?;
        if idempotency_key.is_nil() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Module lifecycle idempotency key must not be nil",
            ));
        }
        if expected_revision < 0 {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Static module lifecycle revision must not be negative",
            ));
        }
        let slug = slug.trim().to_string();
        if slug.is_empty() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Module slug must not be empty",
            ));
        }
        let runtime_ctx = ctx.data::<ServerRuntimeContext>()?;
        let registry = ctx.data::<ModuleRegistry>()?;

        request_module_composition_build(
            runtime_ctx,
            registry,
            PlatformCompositionModuleMutation {
                context: module_command_context(auth.user_id, None, idempotency_key),
                expected_revision,
                change: PlatformCompositionModuleChange::Uninstall { module_slug: slug },
            },
        )
        .await
    }

    async fn upgrade_module(
        &self,
        ctx: &Context<'_>,
        slug: String,
        version: String,
        expected_revision: i64,
        idempotency_key: Uuid,
    ) -> Result<BuildJob> {
        let auth = ensure_platform_composition_operator(ctx).await?;
        if idempotency_key.is_nil() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Module lifecycle idempotency key must not be nil",
            ));
        }
        if expected_revision < 0 {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Static module lifecycle revision must not be negative",
            ));
        }
        let slug = slug.trim().to_string();
        if slug.is_empty() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Module slug must not be empty",
            ));
        }
        let version = version.trim().to_string();
        if version.is_empty() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Module version must not be empty",
            ));
        }
        let runtime_ctx = ctx.data::<ServerRuntimeContext>()?;
        let registry = ctx.data::<ModuleRegistry>()?;

        request_module_composition_build(
            runtime_ctx,
            registry,
            PlatformCompositionModuleMutation {
                context: module_command_context(auth.user_id, None, idempotency_key),
                expected_revision,
                change: PlatformCompositionModuleChange::Upgrade {
                    module_slug: slug,
                    version,
                },
            },
        )
        .await
    }

    async fn toggle_module(
        &self,
        ctx: &Context<'_>,
        module_slug: String,
        enabled: bool,
        expected_revision: i64,
        idempotency_key: Uuid,
    ) -> Result<TenantModule> {
        let (auth, tenant) = ensure_modules_manage_permission(ctx).await?;
        let module_slug = module_slug.trim().to_string();
        if module_slug.is_empty() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Module slug must not be empty",
            ));
        }
        if idempotency_key.is_nil() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Module lifecycle idempotency key must not be nil",
            ));
        }
        if expected_revision < 0 {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Static module lifecycle revision must not be negative",
            ));
        }
        let expected_revision = u64::try_from(expected_revision).map_err(|_| {
            <FieldError as GraphQLError>::bad_user_input(
                "Static module lifecycle revision is outside the supported range",
            )
        })?;
        let db = ctx.data::<DatabaseConnection>()?;
        let registry = ctx.data::<ModuleRegistry>()?;

        let module = ModuleLifecycleService::toggle_module(
            db,
            lifecycle_event_writer(ctx)?,
            registry,
            tenant.id,
            &module_slug,
            enabled,
            module_command_context(auth.user_id, Some(tenant.id), idempotency_key),
            expected_revision,
        )
        .await
        .map_err(map_toggle_module_error)?;

        if let Ok(runtime_ctx) =
            ctx.data::<crate::services::server_runtime_context::ServerRuntimeContext>()
        {
            runtime_ctx
                .effective_policy_cache()
                .invalidate_tenant(tenant.id);
        }

        TenantModule::try_from(module).map_err(|_| {
            <FieldError as GraphQLError>::internal_error(
                "Static module lifecycle revision is outside the GraphQL range",
            )
        })
    }

    async fn set_artifact_tenant_enabled(
        &self,
        ctx: &Context<'_>,
        installation_id: Uuid,
        enabled: bool,
        expected_revision: i64,
        reason: String,
        idempotency_key: Uuid,
    ) -> Result<ArtifactTenantLifecycle> {
        let (auth, tenant) = ensure_modules_manage_permission(ctx).await?;
        if installation_id.is_nil() || idempotency_key.is_nil() || expected_revision <= 0 {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Artifact tenant lifecycle requires non-nil installation and idempotency identities plus a positive expected revision",
            ));
        }
        if reason.trim().is_empty() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Artifact tenant lifecycle requires a non-empty reason",
            ));
        }
        let expected_revision = u64::try_from(expected_revision).map_err(|_| {
            <FieldError as GraphQLError>::bad_user_input(
                "Artifact tenant lifecycle revision is outside the supported range",
            )
        })?;
        let authority = serving_authorization(ctx, &auth, tenant.id).await?;
        let installation =
            artifact_lifecycle_control_plane(ctx)?.authorized_artifact_serving(authority);
        let command_context =
            module_command_context(auth.user_id, Some(tenant.id), idempotency_key);
        let revision = if enabled {
            installation
                .enable_artifact_for_tenant(ArtifactTenantEnableRequest {
                    installation_id,
                    tenant_id: tenant.id,
                    expected_revision,
                    context: command_context,
                    reason,
                })
                .await
                .map(|result| result.revision)
        } else {
            installation
                .disable_artifact_for_tenant(ArtifactTenantDisableRequest {
                    installation_id,
                    tenant_id: tenant.id,
                    expected_revision,
                    context: command_context,
                    reason,
                })
                .await
                .map(|result| result.revision)
        }
        .map_err(map_artifact_tenant_lifecycle_error)?;
        let revision = i64::try_from(revision).map_err(|_| {
            <FieldError as GraphQLError>::internal_error(
                "Artifact tenant lifecycle revision is outside the GraphQL range",
            )
        })?;
        if let Ok(runtime_ctx) =
            ctx.data::<crate::services::server_runtime_context::ServerRuntimeContext>()
        {
            runtime_ctx
                .effective_policy_cache()
                .invalidate_tenant(tenant.id);
        }
        Ok(ArtifactTenantLifecycle {
            installation_id,
            enabled,
            revision,
            expected_revision: revision,
        })
    }

    /// Activates one admitted artifact only in the authenticated tenant scope.
    /// Platform-scope activation has no tenant-derived authorization fallback.
    async fn activate_tenant_artifact(
        &self,
        ctx: &Context<'_>,
        installation_id: Uuid,
        expected_revision: i64,
        reason: String,
        idempotency_key: Uuid,
    ) -> Result<ArtifactActivation> {
        let (auth, tenant) = ensure_modules_manage_permission(ctx).await?;
        let expected_revision = artifact_lifecycle_expected_revision(
            installation_id,
            expected_revision,
            &reason,
            idempotency_key,
        )?;
        let authority = serving_authorization(ctx, &auth, tenant.id).await?;
        let result = artifact_lifecycle_control_plane(ctx)?
            .authorized_artifact_serving(authority)
            .activate_artifact(ArtifactActivationRequest {
                installation_id,
                scope: tenant_artifact_scope(tenant.id),
                expected_revision,
                context: module_command_context(auth.user_id, Some(tenant.id), idempotency_key),
                reason,
            })
            .await
            .map_err(map_artifact_installation_lifecycle_error)?;

        if let Ok(runtime_ctx) =
            ctx.data::<crate::services::server_runtime_context::ServerRuntimeContext>()
        {
            runtime_ctx
                .effective_policy_cache()
                .invalidate_tenant(tenant.id);
        }

        Ok(ArtifactActivation {
            installation_id,
            operation_id: result.operation_id,
            predecessor_installation_id: result.predecessor_installation_id,
            installation_revision: artifact_lifecycle_revision(result.installation_revision)?,
            predecessor_revision: result
                .predecessor_revision
                .map(artifact_lifecycle_revision)
                .transpose()?,
        })
    }

    /// Removes runtime bindings for one active artifact only in the authenticated
    /// tenant scope. It does not delete retained data or evidence.
    async fn deactivate_tenant_artifact(
        &self,
        ctx: &Context<'_>,
        installation_id: Uuid,
        expected_revision: i64,
        reason: String,
        idempotency_key: Uuid,
    ) -> Result<ArtifactDeactivation> {
        let (auth, tenant) = ensure_modules_manage_permission(ctx).await?;
        let expected_revision = artifact_lifecycle_expected_revision(
            installation_id,
            expected_revision,
            &reason,
            idempotency_key,
        )?;
        let authority = serving_authorization(ctx, &auth, tenant.id).await?;
        let result = artifact_lifecycle_control_plane(ctx)?
            .authorized_artifact_serving(authority)
            .deactivate_artifact(ArtifactDeactivationRequest {
                installation_id,
                scope: tenant_artifact_scope(tenant.id),
                expected_revision,
                context: module_command_context(auth.user_id, Some(tenant.id), idempotency_key),
                reason,
            })
            .await
            .map_err(map_artifact_installation_lifecycle_error)?;

        if let Ok(runtime_ctx) =
            ctx.data::<crate::services::server_runtime_context::ServerRuntimeContext>()
        {
            runtime_ctx
                .effective_policy_cache()
                .invalidate_tenant(tenant.id);
        }

        Ok(ArtifactDeactivation {
            installation_id,
            operation_id: result.operation_id,
            revision: artifact_lifecycle_revision(result.revision)?,
        })
    }

    /// Removes one inactive artifact selection only in the authenticated tenant
    /// scope. CAS and retained data collection remain separate owner policies.
    async fn uninstall_tenant_artifact(
        &self,
        ctx: &Context<'_>,
        installation_id: Uuid,
        expected_revision: i64,
        reason: String,
        idempotency_key: Uuid,
    ) -> Result<ArtifactUninstall> {
        let (auth, tenant) = ensure_modules_manage_permission(ctx).await?;
        let expected_revision = artifact_lifecycle_expected_revision(
            installation_id,
            expected_revision,
            &reason,
            idempotency_key,
        )?;
        let authority = serving_authorization(ctx, &auth, tenant.id).await?;
        let result = artifact_lifecycle_control_plane(ctx)?
            .authorized_artifact_serving(authority)
            .uninstall_artifact(ArtifactUninstallRequest {
                installation_id,
                scope: tenant_artifact_scope(tenant.id),
                expected_revision,
                context: module_command_context(auth.user_id, Some(tenant.id), idempotency_key),
                reason,
            })
            .await
            .map_err(map_artifact_installation_lifecycle_error)?;

        if let Ok(runtime_ctx) =
            ctx.data::<crate::services::server_runtime_context::ServerRuntimeContext>()
        {
            runtime_ctx
                .effective_policy_cache()
                .invalidate_tenant(tenant.id);
        }

        Ok(ArtifactUninstall {
            installation_id,
            operation_id: result.operation_id,
            revision: artifact_lifecycle_revision(result.revision)?,
        })
    }

    /// Executes exactly the admitted Command binding selected by an Action or
    /// Form contribution. The host never receives a raw dynamic-binding
    /// mutation: contribution lookup, dynamic RBAC, schema validation,
    /// idempotency, and audited sandbox execution share the HTTP adapter.
    async fn execute_artifact_ui_action(
        &self,
        ctx: &Context<'_>,
        installation_id: Uuid,
        contribution_id: String,
        input: Json<serde_json::Value>,
        idempotency_key: Uuid,
    ) -> Result<Json<serde_json::Value>> {
        ensure_modules_read_permission(ctx).await?;
        if installation_id.is_nil() || contribution_id.trim().is_empty() || idempotency_key.is_nil()
        {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Artifact UI action requires non-nil installation and idempotency identities plus a contribution ID",
            ));
        }
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let tenant = ctx.data::<TenantContext>()?;
        let runtime_ctx = ctx.data::<ServerRuntimeContext>()?;
        let output = execute_artifact_ui_action_service(
            runtime_ctx,
            tenant.id,
            auth.user_id,
            installation_id,
            &contribution_id,
            input.0,
            Some(idempotency_key),
        )
        .await
        .map_err(map_artifact_ui_action_error)?;
        Ok(Json(output))
    }

    /// Materializes an encrypted settings recovery point for a retired installation.
    /// The source installation must already be inactive/uninstalled.
    async fn create_tenant_artifact_settings_recovery_point(
        &self,
        ctx: &Context<'_>,
        installation_id: Uuid,
        expected_installation_revision: i64,
        expected_settings_revision: i64,
        reason: String,
        idempotency_key: Uuid,
    ) -> Result<ArtifactSettingsRecoveryPointReceipt> {
        let (auth, tenant) = ensure_modules_manage_permission(ctx).await?;
        if idempotency_key.is_nil()
            || expected_installation_revision < 0
            || expected_settings_revision < 0
        {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Recovery point creation requires non-nil idempotency key and non-negative revisions",
            ));
        }
        let service = artifact_settings_recovery_runtime(ctx)?;

        let result = service
            .create_recovery_point(ArtifactSettingsRecoveryPointCreateRequest {
                tenant_id: tenant.id,
                installation_id,
                expected_installation_revision: u64::try_from(expected_installation_revision)
                    .map_err(|_| {
                        <FieldError as GraphQLError>::bad_user_input(
                            "Artifact installation revision is outside the supported range",
                        )
                    })?,
                expected_settings_revision: u64::try_from(expected_settings_revision).map_err(
                    |_| {
                        <FieldError as GraphQLError>::bad_user_input(
                            "Artifact settings revision is outside the supported range",
                        )
                    },
                )?,
                context: module_command_context(auth.user_id, Some(tenant.id), idempotency_key),
                reason,
            })
            .await
            .map_err(map_artifact_settings_recovery_error)?;

        Ok(ArtifactSettingsRecoveryPointReceipt {
            recovery_point_id: result.recovery_point_id,
            settings_instance_id: result.settings_instance_id,
            settings_revision: i64::try_from(result.settings_revision).map_err(|_| {
                <FieldError as GraphQLError>::internal_error(
                    "Artifact settings revision exceeds the GraphQL integer range",
                )
            })?,
            retain_until: result.retain_until.to_rfc3339(),
        })
    }

    /// Purges dynamic artifact settings for a retired installation. Requires an
    /// existing recovery point and is denied if the artifact is active/installed.
    async fn purge_tenant_artifact_settings(
        &self,
        ctx: &Context<'_>,
        installation_id: Uuid,
        recovery_point_id: Uuid,
        expected_installation_revision: i64,
        expected_settings_revision: i64,
        reason: String,
        idempotency_key: Uuid,
    ) -> Result<ArtifactSettingsPurgeReceipt> {
        let (auth, tenant) = ensure_modules_manage_permission(ctx).await?;
        if idempotency_key.is_nil()
            || expected_installation_revision < 0
            || expected_settings_revision < 0
        {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Settings purge requires non-nil idempotency key and non-negative revisions",
            ));
        }
        let service = artifact_settings_recovery_runtime(ctx)?;

        let result = service
            .purge(ArtifactSettingsPurgeRequest {
                tenant_id: tenant.id,
                installation_id,
                recovery_point_id,
                expected_installation_revision: u64::try_from(expected_installation_revision)
                    .map_err(|_| {
                        <FieldError as GraphQLError>::bad_user_input(
                            "Artifact installation revision is outside the supported range",
                        )
                    })?,
                expected_settings_revision: u64::try_from(expected_settings_revision).map_err(
                    |_| {
                        <FieldError as GraphQLError>::bad_user_input(
                            "Artifact settings revision is outside the supported range",
                        )
                    },
                )?,
                context: module_command_context(auth.user_id, Some(tenant.id), idempotency_key),
                reason,
            })
            .await
            .map_err(map_artifact_settings_recovery_error)?;

        if let Ok(runtime_ctx) = ctx.data::<ServerRuntimeContext>() {
            runtime_ctx
                .effective_policy_cache()
                .invalidate_tenant(tenant.id);
        }

        Ok(ArtifactSettingsPurgeReceipt {
            purge_operation_id: result.purge_operation_id,
            recovery_point_id: result.recovery_point_id,
            tombstone_revision: i64::try_from(result.tombstone_revision).map_err(|_| {
                <FieldError as GraphQLError>::internal_error(
                    "Artifact settings tombstone revision exceeds the GraphQL integer range",
                )
            })?,
        })
    }

    /// Restores settings from a recovery point into a fresh non-serving settings instance.
    async fn restore_tenant_artifact_settings(
        &self,
        ctx: &Context<'_>,
        recovery_point_id: Uuid,
        target_installation_id: Option<Uuid>,
        expected_target_installation_revision: Option<i64>,
        reason: String,
        idempotency_key: Uuid,
    ) -> Result<ArtifactSettingsRestoreReceipt> {
        let (auth, tenant) = ensure_modules_manage_permission(ctx).await?;
        if idempotency_key.is_nil() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Settings restore requires a non-nil idempotency key",
            ));
        }
        let service = artifact_settings_recovery_runtime(ctx)?;

        let result = service
            .restore(ArtifactSettingsRestoreRequest {
                tenant_id: tenant.id,
                recovery_point_id,
                target_installation_id,
                expected_target_installation_revision: expected_target_installation_revision
                    .map(|revision| {
                        u64::try_from(revision).map_err(|_| {
                            <FieldError as GraphQLError>::bad_user_input(
                                "Artifact target installation revision must not be negative",
                            )
                        })
                    })
                    .transpose()?,
                context: module_command_context(auth.user_id, Some(tenant.id), idempotency_key),
                reason,
            })
            .await
            .map_err(map_artifact_settings_recovery_error)?;

        if let Ok(runtime_ctx) = ctx.data::<ServerRuntimeContext>() {
            runtime_ctx
                .effective_policy_cache()
                .invalidate_tenant(tenant.id);
        }

        Ok(ArtifactSettingsRestoreReceipt {
            restore_operation_id: result.restore_operation_id,
            recovery_point_id: result.recovery_point_id,
            new_settings_instance_id: result.settings_instance_id,
            target_installation_id: result.target_installation_id,
        })
    }

    /// Purges structured data records for a retired artifact namespace.
    /// Denied if the artifact is currently active or installed.
    async fn purge_tenant_artifact_data(
        &self,
        ctx: &Context<'_>,
        installation_id: Uuid,
        expected_namespace_revision: i64,
        reason: String,
        idempotency_key: Uuid,
    ) -> Result<ArtifactDataPurgeReceipt> {
        let (auth, tenant) = ensure_modules_manage_permission(ctx).await?;
        let principal = ctx
            .data::<AuthPrincipalContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        require_direct_control_plane_user(
            RbacControlPlanePrincipal {
                tenant_id: auth.tenant_id,
                principal_kind: principal.kind,
            },
            tenant.id,
        )
        .map_err(|_| {
            <FieldError as GraphQLError>::permission_denied(
                "Artifact data purge requires a direct tenant session",
            )
        })?;
        if installation_id.is_nil() || idempotency_key.is_nil() || expected_namespace_revision <= 0
        {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Data purge requires an installation ID, non-nil idempotency key, and a positive namespace revision",
            ));
        }
        let control_plane = artifact_lifecycle_control_plane(ctx)?;
        let authority = ctx
            .data_opt::<rustok_rbac::graphql::RbacMutationAuthorityHandle>()
            .cloned()
            .ok_or_else(|| {
                <FieldError as GraphQLError>::internal_error(
                    "Artifact data purge authority is unavailable",
                )
            })?;
        let service =
            control_plane.artifact_data_purge(ServerArtifactDataPurgeAuthorizer(authority));

        let result = service
            .purge(ArtifactDataPurgeRequest {
                installation_id,
                expected_namespace_revision: u64::try_from(expected_namespace_revision).map_err(
                    |_| {
                        <FieldError as GraphQLError>::bad_user_input(
                            "Artifact data namespace revision is outside the supported range",
                        )
                    },
                )?,
                context: module_command_context(auth.user_id, Some(tenant.id), idempotency_key),
                reason,
            })
            .await
            .map_err(map_artifact_data_purge_error)?;

        if let Ok(runtime_ctx) = ctx.data::<ServerRuntimeContext>() {
            runtime_ctx
                .effective_policy_cache()
                .invalidate_tenant(tenant.id);
        }

        Ok(ArtifactDataPurgeReceipt {
            namespace_revision: i64::try_from(result.namespace_revision).map_err(|_| {
                <FieldError as GraphQLError>::internal_error(
                    "Artifact data namespace revision exceeds the GraphQL integer range",
                )
            })?,
            purged_records: i64::try_from(result.purged_records).map_err(|_| {
                <FieldError as GraphQLError>::internal_error(
                    "Artifact data record count exceeds the GraphQL integer range",
                )
            })?,
        })
    }

    async fn retry_failed_module_operation_post_hook(
        &self,
        ctx: &Context<'_>,
        operation_id: Uuid,
        idempotency_key: Uuid,
        expected_revision: i64,
    ) -> Result<ModuleOperationRecoveryPlan> {
        let (auth, tenant) = ensure_modules_manage_permission(ctx).await?;
        if operation_id.is_nil() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Module operation id must not be nil",
            ));
        }
        if idempotency_key.is_nil() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Module lifecycle idempotency key must not be nil",
            ));
        }
        if expected_revision < 0 {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Static module lifecycle revision must not be negative",
            ));
        }
        let expected_revision = u64::try_from(expected_revision).map_err(|_| {
            <FieldError as GraphQLError>::bad_user_input(
                "Static module lifecycle revision is outside the supported range",
            )
        })?;
        let db = ctx.data::<DatabaseConnection>()?;
        let registry = ctx.data::<ModuleRegistry>()?;

        let plan = ModuleLifecycleService::retry_failed_post_hook_operation(
            db,
            lifecycle_event_writer(ctx)?,
            registry,
            tenant.id,
            operation_id,
            module_command_context(auth.user_id, Some(tenant.id), idempotency_key),
            expected_revision,
        )
        .await
        .map_err(map_module_operation_recovery_error)?;

        ModuleOperationRecoveryPlan::try_from(rustok_api::ModuleOperationRecoveryPlanView::from(
            plan,
        ))
    }

    async fn compensate_failed_module_operation(
        &self,
        ctx: &Context<'_>,
        operation_id: Uuid,
        idempotency_key: Uuid,
        expected_revision: i64,
    ) -> Result<TenantModule> {
        let (auth, tenant) = ensure_modules_manage_permission(ctx).await?;
        if operation_id.is_nil() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Module operation id must not be nil",
            ));
        }
        if idempotency_key.is_nil() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Module lifecycle idempotency key must not be nil",
            ));
        }
        if expected_revision < 0 {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Static module lifecycle revision must not be negative",
            ));
        }
        let expected_revision = u64::try_from(expected_revision).map_err(|_| {
            <FieldError as GraphQLError>::bad_user_input(
                "Static module lifecycle revision is outside the supported range",
            )
        })?;
        let db = ctx.data::<DatabaseConnection>()?;
        let registry = ctx.data::<ModuleRegistry>()?;

        let module = ModuleLifecycleService::compensate_failed_operation(
            db,
            lifecycle_event_writer(ctx)?,
            registry,
            tenant.id,
            operation_id,
            module_command_context(auth.user_id, Some(tenant.id), idempotency_key),
            expected_revision,
        )
        .await
        .map_err(map_module_operation_recovery_error)?;

        if let Ok(runtime_ctx) = ctx.data::<ServerRuntimeContext>() {
            runtime_ctx
                .effective_policy_cache()
                .invalidate_tenant(tenant.id);
        }

        TenantModule::try_from(module).map_err(|_| {
            <FieldError as GraphQLError>::internal_error(
                "Static module lifecycle revision is outside the GraphQL range",
            )
        })
    }

    async fn update_module_settings(
        &self,
        ctx: &Context<'_>,
        module_slug: String,
        settings: String,
        expected_revision: i64,
        idempotency_key: Uuid,
    ) -> Result<TenantModule> {
        let (auth, tenant) = ensure_modules_manage_permission(ctx).await?;
        let module_slug = module_slug.trim().to_string();
        if module_slug.is_empty() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Module slug must not be empty",
            ));
        }
        if idempotency_key.is_nil() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Module settings idempotency key must not be nil",
            ));
        }
        if expected_revision < 0 {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Static module lifecycle revision must not be negative",
            ));
        }
        let expected_revision = u64::try_from(expected_revision).map_err(|_| {
            <FieldError as GraphQLError>::bad_user_input(
                "Static module lifecycle revision is outside the supported range",
            )
        })?;
        let db = ctx.data::<DatabaseConnection>()?;
        let registry = ctx.data::<ModuleRegistry>()?;

        let settings_json = rustok_settings::parse_settings_json(&settings).map_err(|_| {
            <FieldError as GraphQLError>::bad_user_input("Invalid JSON in settings")
        })?;

        let module = ModuleLifecycleService::update_module_settings(
            db,
            lifecycle_event_writer(ctx)?,
            registry,
            tenant.id,
            &module_slug,
            settings_json,
            module_command_context(auth.user_id, Some(tenant.id), idempotency_key),
            expected_revision,
        )
        .await
        .map_err(|err| match err {
            UpdateModuleSettingsError::UnknownModule => FieldError::new("Unknown module"),
            UpdateModuleSettingsError::ModuleNotEnabled(_) => {
                <FieldError as GraphQLError>::bad_user_input(
                    "Module is not enabled for this tenant",
                )
            }
            UpdateModuleSettingsError::InvalidSettings => {
                <FieldError as GraphQLError>::bad_user_input(
                    "Module settings must be a JSON object",
                )
            }
            UpdateModuleSettingsError::SettingsSchemaUnavailable => {
                module_settings_schema_unavailable()
            }
            UpdateModuleSettingsError::DistributionRolloutInProgress => {
                module_settings_rollout_in_progress()
            }
            UpdateModuleSettingsError::Validation(message) => {
                <FieldError as GraphQLError>::bad_user_input(&message)
            }
            UpdateModuleSettingsError::IdempotencyConflict => FieldError::new(
                "Module settings idempotency key was reused for a different command",
            )
            .extend_with(|_, extensions| {
                extensions.set("code", "IDEMPOTENCY_CONFLICT");
                extensions.set("retryable_issue", false);
            }),
            UpdateModuleSettingsError::SettingsSnapshotConflict => FieldError::new(
                "Module settings changed since the reviewed snapshot",
            )
            .extend_with(|_, extensions| {
                extensions.set("code", "MODULE_SETTINGS_SNAPSHOT_CONFLICT");
                extensions.set("retryable_issue", false);
                extensions.set("requires_rereview", true);
            }),
            UpdateModuleSettingsError::ModuleNotEnabledRecorded => {
                <FieldError as GraphQLError>::bad_user_input(
                    "Module is not enabled for this tenant",
                )
            }
            UpdateModuleSettingsError::RevisionConflict { expected, current } => {
                FieldError::new(format!(
                    "Module lifecycle revision conflict: expected {expected}, current {current}"
                ))
                .extend_with(|_, extensions| {
                    extensions.set("code", "REVISION_CONFLICT");
                    extensions.set(
                        "expected_revision",
                        i64::try_from(expected).unwrap_or(i64::MAX),
                    );
                    extensions.set(
                        "current_revision",
                        i64::try_from(current).unwrap_or(i64::MAX),
                    );
                })
            }
            UpdateModuleSettingsError::RevisionConflictRecorded => FieldError::new(
                "Module lifecycle revision changed; reload the current module state",
            )
            .extend_with(|_, extensions| {
                extensions.set("code", "REVISION_CONFLICT");
                extensions.set("retryable_issue", false);
                extensions.set("requires_reload", true);
            }),
            UpdateModuleSettingsError::OperationInProgress => FieldError::new(
                "Module lifecycle operation is already active",
            )
            .extend_with(|_, extensions| {
                extensions.set("code", "MODULE_LIFECYCLE_OPERATION_IN_PROGRESS");
            }),
            UpdateModuleSettingsError::Manifest(err) => map_manifest_error(err),
            UpdateModuleSettingsError::Policy(err) => {
                graphql_mutation_internal_error("Module settings policy is unavailable", err)
            }
            UpdateModuleSettingsError::Database(err) => {
                graphql_mutation_internal_error("Module settings storage is unavailable", err)
            }
        })?;

        if let Ok(runtime_ctx) = ctx.data::<ServerRuntimeContext>() {
            runtime_ctx
                .effective_policy_cache()
                .invalidate_tenant(tenant.id);
        }

        TenantModule::try_from(module).map_err(|_| {
            <FieldError as GraphQLError>::internal_error(
                "Static module lifecycle revision is outside the GraphQL range",
            )
        })
    }

    /// Finalize a converged module release transition, closing the rollback window.
    async fn finalize_module_transition(
        &self,
        ctx: &Context<'_>,
        operation_id: Uuid,
        expected_revision: i64,
        idempotency_key: Uuid,
    ) -> Result<crate::graphql::transition_lifecycle::ModuleTransitionCheckpointGql> {
        let (auth, tenant) = ensure_modules_manage_permission(ctx).await?;
        if operation_id.is_nil() || idempotency_key.is_nil() || expected_revision <= 0 {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Transition finalization requires non-nil operation and idempotency identities plus a positive expected revision",
            ));
        }
        let authority = serving_authorization(ctx, &auth, tenant.id).await?;
        let receipt = artifact_lifecycle_control_plane(ctx)?
            .authorized_artifact_transitions(authority)
            .finalize(rustok_modules::ModuleTransitionFinalizeCommand {
                operation_id,
                expected_revision: u64::try_from(expected_revision).map_err(|_| {
                    <FieldError as GraphQLError>::bad_user_input(
                        "Transition revision is outside the supported range",
                    )
                })?,
                context: module_command_context(auth.user_id, Some(tenant.id), idempotency_key),
                actor_can_manage_modules: true,
            })
            .await
            .map_err(crate::graphql::transition_lifecycle::map_transition_service_error)?;

        if let Ok(runtime_ctx) = ctx.data::<ServerRuntimeContext>() {
            runtime_ctx
                .effective_policy_cache()
                .invalidate_tenant(tenant.id);
        }

        rustok_api::ModuleTransitionCheckpointView::from(receipt.checkpoint).try_into()
    }

    /// Starts (or resumes) a governed automatic transition to one admitted
    /// artifact in the authenticated tenant scope.
    ///
    /// Everything security-relevant is composed by the host: required
    /// executor pools, their runtime fingerprints, pool generations, and
    /// the owner placement policy come from this node's governed readiness
    /// composition, never from the caller. The caller supplies only the
    /// candidate installation, the revision it observed, the observation
    /// window, and the audit reason. The transition fails closed when the
    /// deployment has not configured governed readiness, when preflight
    /// classifies the pair as a maintenance transition, or when any
    /// required pool lacks current smoke evidence.
    async fn start_governed_tenant_artifact_transition(
        &self,
        ctx: &Context<'_>,
        installation_id: Uuid,
        expected_revision: i64,
        observation_seconds: i64,
        reason: String,
        idempotency_key: Uuid,
    ) -> Result<GovernedArtifactTransition> {
        let (auth, tenant) = ensure_modules_manage_permission(ctx).await?;
        let expected_revision = artifact_lifecycle_expected_revision(
            installation_id,
            expected_revision,
            &reason,
            idempotency_key,
        )?;
        let observation_seconds = u64::try_from(observation_seconds).map_err(|_| {
            <FieldError as GraphQLError>::bad_user_input(
                "Governed transition observation window must be a positive number of seconds",
            )
        })?;
        if observation_seconds == 0 || observation_seconds > 7 * 24 * 60 * 60 {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Governed transition observation window must be positive and no longer than seven days",
            ));
        }
        let runtime_ctx = ctx.data::<ServerRuntimeContext>().map_err(|_| {
            <FieldError as GraphQLError>::internal_error(
                "Governed readiness composition is unavailable on this node",
            )
        })?;
        let authority = serving_authorization(ctx, &auth, tenant.id).await?;
        let transitions =
            artifact_lifecycle_control_plane(ctx)?.authorized_artifact_transitions(authority);
        let activation_request = ArtifactActivationRequest {
            installation_id,
            scope: tenant_artifact_scope(tenant.id),
            expected_revision,
            context: module_command_context(auth.user_id, Some(tenant.id), idempotency_key),
            reason: reason.clone(),
        };
        if let Some(receipt) = transitions
            .replay_authorized_governed_activation(&activation_request)
            .await
            .map_err(crate::graphql::transition_lifecycle::map_governed_transition_error)?
        {
            runtime_ctx
                .effective_policy_cache()
                .invalidate_tenant(tenant.id);
            return governed_activation_receipt_view(installation_id, receipt);
        }
        let governed = crate::services::artifact_runtime::governed_readiness(runtime_ctx)
            .await
            .map_err(|error| {
                graphql_mutation_internal_error(
                    "Governed readiness composition is unavailable on this node",
                    error,
                )
            })?;
        let receipt = transitions
            .start_governed_automatic_artifact_transition(
                GovernedArtifactTransitionCommand {
                    candidate_installation_id: installation_id,
                    scope: tenant_artifact_scope(tenant.id),
                    expected_candidate_revision: expected_revision,
                    context: activation_request.context,
                    reason,
                    actor_can_manage_modules: true,
                    placement_policy: governed.placement_policy.clone(),
                    required_pools: governed.required_pools.clone(),
                    observation_duration: std::time::Duration::from_secs(observation_seconds),
                },
                &governed.readiness_services,
            )
            .await
            .map_err(crate::graphql::transition_lifecycle::map_governed_transition_error)?;

        runtime_ctx
            .effective_policy_cache()
            .invalidate_tenant(tenant.id);

        governed_activation_receipt_view(installation_id, receipt)
    }
}

fn governed_activation_receipt_view(
    installation_id: Uuid,
    receipt: rustok_modules::GovernedArtifactTransitionReceipt,
) -> Result<GovernedArtifactTransition> {
    Ok(GovernedArtifactTransition {
        operation_id: receipt.checkpoint.operation_id,
        checkpoint_revision: artifact_lifecycle_revision(receipt.checkpoint.revision)?,
        installation_id,
        installation_revision: artifact_lifecycle_revision(
            receipt.activation.installation_revision,
        )?,
        predecessor_installation_id: receipt.activation.predecessor_installation_id,
        predecessor_revision: receipt
            .activation
            .predecessor_revision
            .map(artifact_lifecycle_revision)
            .transpose()?,
        readiness_receipt_ids: receipt.readiness_receipt_ids,
        resumed: receipt.resumed,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        AuthLifecycleError, ManifestError, ModuleCompositionError, ModuleOperationRecoveryError,
        PlatformCompositionBuildError, PlatformCompositionError, TOGGLE_ERR_UNKNOWN_MODULE,
        ToggleModuleError, graphql_mutation_internal_error, map_create_user_error,
        map_manifest_error, map_module_operation_recovery_error,
        map_platform_composition_build_error, map_platform_composition_error,
        map_toggle_module_error, prepare_user_custom_fields_write,
        require_platform_composition_operator, toggle_err_core_module_cannot_be_disabled,
        toggle_err_has_dependents, toggle_err_hook_failed, toggle_err_incompatible_dependencies,
        toggle_err_missing_dependencies, validate_custom_fields,
    };
    use crate::graphql::artifact_lifecycle::{
        map_artifact_installation_lifecycle_error, map_artifact_tenant_lifecycle_error,
    };
    use crate::models::user_field_definitions::ActiveModel as UserFieldDefinitionActiveModel;
    use async_graphql::ErrorExtensions;
    use rustok_api::{AuthContext, AuthPrincipalContext, AuthPrincipalKind, Permission};
    use rustok_core::UserRole;
    use rustok_migrations::SqliteTestMigrator as Migrator;
    use rustok_test_utils::db::setup_test_db_with_migrations;
    use sea_orm::{
        ActiveModelTrait, DatabaseConnection, Set, entity::prelude::DateTimeWithTimeZone,
    };
    use uuid::Uuid;

    fn platform_operator_auth(tenant_id: Uuid) -> AuthContext {
        AuthContext {
            user_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            tenant_id,
            permissions: vec![Permission::MODULES_MANAGE],
            client_id: None,
            scopes: Vec::new(),
            grant_type: "direct".to_string(),
        }
    }

    #[test]
    fn platform_composition_requires_a_direct_super_admin_with_modules_manage() {
        let tenant_id = Uuid::new_v4();
        let auth = platform_operator_auth(tenant_id);
        assert!(
            require_platform_composition_operator(
                &auth,
                AuthPrincipalContext::new(AuthPrincipalKind::DirectUser),
                tenant_id,
                UserRole::SuperAdmin,
            )
            .is_ok()
        );

        for (principal_kind, role) in [
            (AuthPrincipalKind::DelegatedUser, UserRole::SuperAdmin),
            (AuthPrincipalKind::Service, UserRole::SuperAdmin),
            (AuthPrincipalKind::DirectUser, UserRole::Admin),
        ] {
            assert!(
                require_platform_composition_operator(
                    &auth,
                    AuthPrincipalContext::new(principal_kind),
                    tenant_id,
                    role,
                )
                .is_err()
            );
        }
        let mut narrow = auth.clone();
        narrow.permissions = vec![Permission::MODULES_READ];
        assert!(
            require_platform_composition_operator(
                &narrow,
                AuthPrincipalContext::new(AuthPrincipalKind::DirectUser),
                tenant_id,
                UserRole::SuperAdmin
            )
            .is_err()
        );
        let mut inconsistent = auth;
        inconsistent.grant_type = "client_credentials".into();
        inconsistent.session_id = Uuid::nil();
        inconsistent.client_id = Some(Uuid::new_v4());
        assert!(
            require_platform_composition_operator(
                &inconsistent,
                AuthPrincipalContext::new(AuthPrincipalKind::DirectUser),
                tenant_id,
                UserRole::SuperAdmin
            )
            .is_err()
        );
    }

    fn field_definition_model(
        tenant_id: Uuid,
        field_key: &str,
        field_type: &str,
        is_localized: bool,
        is_required: bool,
        default_value: Option<serde_json::Value>,
    ) -> UserFieldDefinitionActiveModel {
        let now: DateTimeWithTimeZone = chrono::Utc::now().into();
        UserFieldDefinitionActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(tenant_id),
            field_key: Set(field_key.to_string()),
            field_type: Set(field_type.to_string()),
            label: Set(serde_json::json!({"en": field_key})),
            description: Set(None),
            is_localized: Set(is_localized),
            is_required: Set(is_required),
            default_value: Set(default_value),
            validation: Set(None),
            position: Set(0),
            is_active: Set(true),
            created_at: Set(now),
            updated_at: Set(now),
        }
    }

    async fn db_with_definitions(
        definitions: Vec<UserFieldDefinitionActiveModel>,
    ) -> DatabaseConnection {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        for definition in definitions {
            definition
                .insert(&db)
                .await
                .expect("failed to insert user field definition");
        }
        db
    }

    #[test]
    fn create_user_maps_email_exists() {
        let err = map_create_user_error(AuthLifecycleError::EmailAlreadyExists);
        assert!(err.message.contains("already exists"));
    }

    #[test]
    fn create_user_maps_internal_error() {
        let err = map_create_user_error(AuthLifecycleError::Internal(
            crate::error::Error::InternalServerError,
        ));
        assert!(!err.message.is_empty());
    }

    #[test]
    fn toggle_error_maps_database_and_policy_to_internal_errors() {
        let db_err = map_toggle_module_error(ToggleModuleError::Database(sea_orm::DbErr::Custom(
            "db down".to_string(),
        )));
        assert!(!db_err.message.is_empty());

        let policy_err = map_toggle_module_error(ToggleModuleError::Policy("policy".to_string()));
        assert!(!policy_err.message.is_empty());
    }

    #[test]
    fn artifact_purge_errors_hide_storage_details_and_preserve_policy_denial() {
        use rustok_modules::{ArtifactDataError, ArtifactSettingsRecoveryError};
        let data = super::map_artifact_data_purge_error(ArtifactDataError::Storage(
            "private connection string and SQL".to_string(),
        ));
        assert_eq!(data.message, "Artifact data purge is unavailable");
        let settings = super::map_artifact_settings_recovery_error(
            ArtifactSettingsRecoveryError::Storage("private ciphertext and SQL".to_string()),
        );
        assert_eq!(
            settings.message,
            "Artifact settings recovery is unavailable"
        );
        let denied = super::map_artifact_data_purge_error(ArtifactDataError::PolicyDenied);
        assert_eq!(error_code(&denied), Some("PERMISSION_DENIED".to_string()));
        let conflict = super::map_artifact_data_purge_error(ArtifactDataError::IdempotencyConflict);
        assert_eq!(conflict.message, "Idempotency key conflict");
    }

    #[test]
    fn artifact_tenant_lifecycle_conflicts_are_sanitized_and_non_retryable() {
        let mapped = map_artifact_tenant_lifecycle_error(
            rustok_modules::ModuleInstallationError::AdmissionRevisionConflict(
                "tenant lifecycle revision is stale".to_string(),
            ),
        );
        assert_eq!(
            error_code(&mapped),
            Some("ARTIFACT_TENANT_LIFECYCLE_CONFLICT".to_string())
        );
        assert_eq!(extension_bool(&mapped, "retryable_issue"), Some(false));
        assert!(!mapped.message.contains("stale"));
    }

    #[test]
    fn artifact_installation_lifecycle_conflicts_are_sanitized_and_non_retryable() {
        let mapped = map_artifact_installation_lifecycle_error(
            rustok_modules::ModuleInstallationError::AdmissionRevisionConflict(
                "artifact installation revision is stale".to_string(),
            ),
        );
        assert_eq!(
            error_code(&mapped),
            Some("ARTIFACT_INSTALLATION_LIFECYCLE_CONFLICT".to_string())
        );
        assert_eq!(extension_bool(&mapped, "retryable_issue"), Some(false));
        assert!(!mapped.message.contains("stale"));
    }

    fn error_code(error: &async_graphql::Error) -> Option<String> {
        error
            .extensions
            .as_ref()
            .and_then(|extensions| extensions.get("code"))
            .cloned()
            .and_then(|value| value.into_json().ok())
            .and_then(|value| value.as_str().map(ToOwned::to_owned))
    }

    fn extension_string(error: &async_graphql::Error, key: &str) -> Option<String> {
        error
            .extensions
            .as_ref()
            .and_then(|extensions| extensions.get(key))
            .cloned()
            .and_then(|value| value.into_json().ok())
            .and_then(|value| value.as_str().map(ToOwned::to_owned))
    }

    fn extension_bool(error: &async_graphql::Error, key: &str) -> Option<bool> {
        error
            .extensions
            .as_ref()
            .and_then(|extensions| extensions.get(key))
            .cloned()
            .and_then(|value| value.into_json().ok())
            .and_then(|value| value.as_bool())
    }

    struct ToggleCase {
        error: ToggleModuleError,
        expected_message: String,
        expected_code: Option<&'static str>,
        case_name: &'static str,
    }

    fn toggle_error_contract_cases() -> Vec<ToggleCase> {
        vec![
            ToggleCase {
                error: ToggleModuleError::InvalidCommandIdentity,
                expected_message: "Module lifecycle command identity is invalid".to_string(),
                expected_code: Some("BAD_USER_INPUT"),
                case_name: "invalid-command-identity",
            },
            ToggleCase {
                error: ToggleModuleError::InvalidCommandContext,
                expected_message: "Module lifecycle command context is invalid".to_string(),
                expected_code: Some("BAD_USER_INPUT"),
                case_name: "invalid-command-context",
            },
            ToggleCase {
                error: ToggleModuleError::IdempotencyConflict,
                expected_message:
                    "Module lifecycle idempotency key was reused for a different command"
                        .to_string(),
                expected_code: Some("IDEMPOTENCY_CONFLICT"),
                case_name: "idempotency-conflict",
            },
            ToggleCase {
                error: ToggleModuleError::UnknownModule,
                expected_message: TOGGLE_ERR_UNKNOWN_MODULE.to_string(),
                expected_code: Some("BAD_USER_INPUT"),
                case_name: "unknown-module",
            },
            ToggleCase {
                error: ToggleModuleError::CoreModuleCannotBeDisabled("core".into()),
                expected_message: toggle_err_core_module_cannot_be_disabled("core"),
                expected_code: Some("BAD_USER_INPUT"),
                case_name: "core-disable",
            },
            ToggleCase {
                error: ToggleModuleError::MissingDependencies("pricing".into()),
                expected_message: toggle_err_missing_dependencies("pricing"),
                expected_code: Some("BAD_USER_INPUT"),
                case_name: "missing-dependencies",
            },
            ToggleCase {
                error: ToggleModuleError::IncompatibleDependencies("pricing".into()),
                expected_message: toggle_err_incompatible_dependencies("pricing"),
                expected_code: Some("BAD_USER_INPUT"),
                case_name: "incompatible-dependencies",
            },
            ToggleCase {
                error: ToggleModuleError::HasDependents("checkout".into()),
                expected_message: toggle_err_has_dependents("checkout"),
                expected_code: Some("BAD_USER_INPUT"),
                case_name: "has-dependents",
            },
            ToggleCase {
                error: ToggleModuleError::PreHookFailed("boom".into()),
                expected_message: toggle_err_hook_failed("boom"),
                expected_code: Some("MODULE_HOOK_FAILED"),
                case_name: "pre-hook-failed",
            },
            ToggleCase {
                error: ToggleModuleError::PostHookFailed("downstream timeout".into()),
                expected_message: toggle_err_hook_failed("downstream timeout"),
                expected_code: Some("MODULE_HOOK_FAILED"),
                case_name: "post-hook-failed",
            },
            ToggleCase {
                error: ToggleModuleError::Database(sea_orm::DbErr::Custom("db down".to_string())),
                expected_message: "Internal server error".to_string(),
                expected_code: Some("INTERNAL_ERROR"),
                case_name: "database",
            },
            ToggleCase {
                error: ToggleModuleError::Policy("policy".to_string()),
                expected_message: "Internal server error".to_string(),
                expected_code: Some("INTERNAL_ERROR"),
                case_name: "policy",
            },
            ToggleCase {
                error: ToggleModuleError::Manifest(crate::modules::ManifestError::UnknownModule(
                    "custom".into(),
                )),
                expected_message: "Unknown module 'custom'".to_string(),
                expected_code: Some("BAD_USER_INPUT"),
                case_name: "manifest",
            },
            ToggleCase {
                error: ToggleModuleError::Manifest(crate::modules::ManifestError::Read {
                    path: "/private/modules.toml".into(),
                    error: "private diagnostic".into(),
                }),
                expected_message: "Module manifest operation failed".to_string(),
                expected_code: Some("INTERNAL_ERROR"),
                case_name: "manifest-read",
            },
            ToggleCase {
                error: ToggleModuleError::Manifest(
                    crate::modules::ManifestError::MissingModulePackageManifest {
                        slug: "custom".into(),
                        path: "/private/rustok-module.toml".into(),
                    },
                ),
                expected_message: "Module manifest operation failed".to_string(),
                expected_code: Some("INTERNAL_ERROR"),
                case_name: "missing-package-manifest",
            },
            ToggleCase {
                error: ToggleModuleError::SettingsMigrationRequired {
                    module_slug: "blog".into(),
                    reason: "missing required setting 'author'".into(),
                },
                expected_message: "Module 'blog' cannot be enabled: settings migration is required: missing required setting 'author'".to_string(),
                expected_code: Some("BAD_USER_INPUT"),
                case_name: "settings-migration-required",
            },
        ]
    }

    fn toggle_user_input_error_cases() -> Vec<ToggleCase> {
        toggle_error_contract_cases()
            .into_iter()
            .filter(|case| case.expected_code == Some("BAD_USER_INPUT"))
            .collect()
    }

    fn toggle_internal_error_cases() -> Vec<ToggleCase> {
        toggle_error_contract_cases()
            .into_iter()
            .filter(|case| case.expected_code == Some("INTERNAL_ERROR"))
            .collect()
    }

    fn toggle_hook_failed_cases() -> Vec<ToggleCase> {
        toggle_error_contract_cases()
            .into_iter()
            .filter(|case| case.expected_code == Some("MODULE_HOOK_FAILED"))
            .collect()
    }

    fn toggle_idempotency_conflict_cases() -> Vec<ToggleCase> {
        toggle_error_contract_cases()
            .into_iter()
            .filter(|case| case.expected_code == Some("IDEMPOTENCY_CONFLICT"))
            .collect()
    }

    #[test]
    fn mutation_internal_error_redacts_backend_diagnostics() {
        let error = graphql_mutation_internal_error(
            "Mutation unavailable",
            "database password=secret table=module_operations",
        );

        assert_eq!(error.message, "Mutation unavailable");
        assert!(!error.message.contains("database password=secret"));
    }

    #[test]
    fn unavailable_settings_schema_is_actionable_without_exposing_paths() {
        let error = map_toggle_module_error(ToggleModuleError::SettingsSchemaUnavailable(
            "missing /private/rustok-module.toml".into(),
        ));
        assert!(
            error
                .message
                .contains("Deploy a build with valid module metadata")
        );
        assert!(!error.message.contains("/private"));
        assert_eq!(
            error_code(&error.extend()).as_deref(),
            Some("MODULE_SETTINGS_SCHEMA_UNAVAILABLE")
        );
    }

    #[test]
    fn platform_composition_build_error_redacts_owner_diagnostics() {
        let error = map_platform_composition_build_error(PlatformCompositionBuildError::Build(
            "cargo stderr: database password=secret".to_string(),
        ));

        assert_eq!(error.message, "Module composition build is unavailable");
        assert!(!error.message.contains("database password=secret"));
        assert_eq!(
            error_code(&error.extend()).as_deref(),
            Some("INTERNAL_ERROR")
        );
    }

    #[test]
    fn module_recovery_errors_redact_owner_diagnostics() {
        let not_retryable = map_module_operation_recovery_error(
            ModuleOperationRecoveryError::NotRetryable("database password=secret".to_string()),
        );
        assert_eq!(not_retryable.message, "Module operation is not retryable");
        assert!(!not_retryable.message.contains("database password=secret"));

        let changed = map_module_operation_recovery_error(
            ModuleOperationRecoveryError::NotRetryable("hook_settings_changed".to_string()),
        );
        assert!(changed.message.contains("settings changed"));
        let missing =
            map_module_operation_recovery_error(ModuleOperationRecoveryError::NotRetryable(
                "hook_settings_evidence_unavailable".to_string(),
            ));
        assert!(missing.message.contains("cannot be verified"));
        let unverified =
            map_module_operation_recovery_error(ModuleOperationRecoveryError::NotRetryable(
                "hook_identity_and_quiescence_unverified".to_string(),
            ));
        assert!(
            unverified
                .message
                .contains("Automatic recovery is unavailable")
        );
        assert_eq!(
            extension_bool(&unverified.extend(), "retryable_issue"),
            Some(false)
        );
        let transition = map_module_operation_recovery_error(
            ModuleOperationRecoveryError::NotRetryable("release_transition_unresolved".to_string()),
        );
        assert!(transition.message.contains("transition is unresolved"));

        let post_hook =
            map_module_operation_recovery_error(ModuleOperationRecoveryError::PostHookFailed(
                "post-hook database password=secret".to_string(),
            ));
        assert_eq!(post_hook.message, "Module hook failed");
        assert!(!post_hook.message.contains("database password=secret"));
    }

    #[test]
    fn toggle_error_taxonomy_partitions_are_disjoint_and_complete() {
        let all = toggle_error_contract_cases();
        let user = toggle_user_input_error_cases();
        let internal = toggle_internal_error_cases();
        let hook = toggle_hook_failed_cases();
        let idempotency_conflict = toggle_idempotency_conflict_cases();

        assert_eq!(
            all.len(),
            user.len() + internal.len() + hook.len() + idempotency_conflict.len(),
            "toggle taxonomy partition drifted: categories must cover all cases exactly"
        );

        for user_case in &user {
            assert!(
                internal
                    .iter()
                    .all(|case| case.case_name != user_case.case_name),
                "toggle taxonomy partition overlap detected for case: {}",
                user_case.case_name
            );
        }

        assert!(
            all.iter().all(|case| {
                case.expected_code == Some("BAD_USER_INPUT")
                    || case.expected_code == Some("MODULE_HOOK_FAILED")
                    || case.expected_code == Some("INTERNAL_ERROR")
                    || case.expected_code == Some("IDEMPOTENCY_CONFLICT")
            }),
            "toggle taxonomy contains unsupported error code category"
        );

        let mut seen_case_names = std::collections::BTreeSet::new();
        for case in &all {
            assert!(
                seen_case_names.insert(case.case_name),
                "toggle taxonomy contains duplicated case_name: {}",
                case.case_name
            );
        }
    }

    #[test]
    fn toggle_error_mapping_sets_expected_error_codes() {
        for case in toggle_error_contract_cases() {
            let gql = map_toggle_module_error(case.error).extend();
            assert_eq!(
                error_code(&gql).as_deref(),
                case.expected_code,
                "toggle error code drifted for case: {}",
                case.case_name
            );
        }
    }

    #[test]
    fn toggle_user_input_taxonomy_maps_only_to_bad_user_input_code() {
        for case in toggle_user_input_error_cases() {
            let gql = map_toggle_module_error(case.error).extend();
            assert_eq!(
                error_code(&gql).as_deref(),
                Some("BAD_USER_INPUT"),
                "toggle user-input taxonomy must map to BAD_USER_INPUT code for case: {}",
                case.case_name
            );
        }
    }

    #[test]
    fn toggle_hook_failed_taxonomy_maps_only_to_module_hook_failed_code() {
        for case in toggle_hook_failed_cases() {
            let gql = map_toggle_module_error(case.error).extend();
            assert_eq!(
                error_code(&gql).as_deref(),
                Some("MODULE_HOOK_FAILED"),
                "toggle hook-failed taxonomy must map to MODULE_HOOK_FAILED code for case: {}",
                case.case_name
            );
        }
    }

    #[test]
    fn toggle_idempotency_conflicts_are_non_retryable() {
        for case in toggle_idempotency_conflict_cases() {
            let gql = map_toggle_module_error(case.error).extend();
            assert_eq!(
                error_code(&gql).as_deref(),
                Some("IDEMPOTENCY_CONFLICT"),
                "toggle idempotency conflict code drifted for case: {}",
                case.case_name
            );
            assert_eq!(extension_bool(&gql, "retryable_issue"), Some(false));
        }
    }

    #[test]
    fn toggle_internal_error_taxonomy_maps_only_to_internal_error_code() {
        for case in toggle_internal_error_cases() {
            let gql = map_toggle_module_error(case.error).extend();
            assert_eq!(
                error_code(&gql).as_deref(),
                Some("INTERNAL_ERROR"),
                "toggle internal taxonomy must map to INTERNAL_ERROR code for case: {}",
                case.case_name
            );
        }
    }

    #[test]
    fn toggle_internal_error_taxonomy_uses_generic_internal_message() {
        for case in toggle_internal_error_cases() {
            let mapped = map_toggle_module_error(case.error);
            assert!(
                matches!(
                    mapped.message.as_str(),
                    "Internal server error" | "Module manifest operation failed"
                ),
                "toggle internal taxonomy must not leak implementation details for case: {}",
                case.case_name
            );
        }
    }

    #[test]
    fn toggle_error_mapping_matrix_preserves_message_and_code_contract() {
        for case in toggle_error_contract_cases() {
            let mapped = map_toggle_module_error(case.error);
            assert_eq!(
                mapped.message, case.expected_message,
                "toggle message drifted for case: {}",
                case.case_name
            );
            let gql = mapped.extend();
            assert_eq!(
                error_code(&gql).as_deref(),
                case.expected_code,
                "toggle error code drifted for case: {}",
                case.case_name
            );
            assert!(
                !mapped.message.contains("rolled back"),
                "toggle error contract must not reference partial rollback semantics for case: {}",
                case.case_name
            );
        }
    }

    #[test]
    fn toggle_hook_failed_pre_hook_sets_non_retryable_issue_extensions() {
        let mapped = map_toggle_module_error(ToggleModuleError::PreHookFailed("boom".to_string()));
        let gql = mapped.extend();

        assert_eq!(error_code(&gql).as_deref(), Some("MODULE_HOOK_FAILED"));
        assert_eq!(extension_bool(&gql, "retryable_issue"), Some(false));
        assert_eq!(
            extension_string(&gql, "operation_issue").as_deref(),
            Some("pre_hook_failed")
        );
    }

    #[test]
    fn toggle_hook_failed_post_hook_sets_non_retryable_issue_extensions() {
        let mapped = map_toggle_module_error(ToggleModuleError::PostHookFailed(
            "downstream timeout".to_string(),
        ));
        let gql = mapped.extend();

        assert_eq!(error_code(&gql).as_deref(), Some("MODULE_HOOK_FAILED"));
        assert_eq!(extension_bool(&gql, "retryable_issue"), Some(false));
        assert_eq!(
            extension_string(&gql, "operation_issue").as_deref(),
            Some("post_hook_failed")
        );
    }

    #[test]
    fn toggle_error_taxonomy_matrix_stays_stable() {
        for case in toggle_user_input_error_cases() {
            let field_error = map_toggle_module_error(case.error);
            assert_eq!(
                field_error.message, case.expected_message,
                "toggle error taxonomy drifted for case: {}",
                case.case_name
            );
            assert!(
                !field_error.message.contains("rolled back"),
                "toggle error taxonomy unexpectedly references partial rollback for case: {}",
                case.case_name
            );
        }
    }

    #[test]
    fn manifest_error_maps_validation_errors_to_user_messages() {
        let err = map_manifest_error(ManifestError::RequiredModule("pages".to_string()));
        assert!(err.message.contains("required"));
    }

    #[test]
    fn platform_composition_error_maps_revision_conflict_with_expected_and_current() {
        let err = map_platform_composition_error(PlatformCompositionError::RevisionConflict {
            expected: 3,
            current: 5,
        });
        assert_eq!(
            err.message,
            "Platform composition revision conflict: expected 3, current 5"
        );
        let gql = err.extend();
        assert_eq!(
            error_code(&gql).as_deref(),
            Some("BAD_USER_INPUT"),
            "revision conflict must stay in user-facing conflict taxonomy"
        );
    }

    #[test]
    fn platform_composition_error_matrix_preserves_taxonomy_for_internal_and_user_paths() {
        struct Case {
            name: &'static str,
            error: PlatformCompositionError,
            expected_code: &'static str,
            message_fragment: &'static str,
            forbidden_fragment: Option<&'static str>,
        }

        let cases = vec![
            Case {
                name: "revision conflict",
                error: PlatformCompositionError::RevisionConflict {
                    expected: 7,
                    current: 9,
                },
                expected_code: "BAD_USER_INPUT",
                message_fragment: "revision conflict",
                forbidden_fragment: None,
            },
            Case {
                name: "serialize failure",
                error: PlatformCompositionError::Serialize("serde exploded".to_string()),
                expected_code: "INTERNAL_ERROR",
                message_fragment: "module composition is unavailable",
                forbidden_fragment: Some("serde exploded"),
            },
            Case {
                name: "deserialize failure",
                error: PlatformCompositionError::Deserialize("bad snapshot".to_string()),
                expected_code: "INTERNAL_ERROR",
                message_fragment: "module composition is unavailable",
                forbidden_fragment: Some("bad snapshot"),
            },
            Case {
                name: "database failure",
                error: PlatformCompositionError::Database(sea_orm::DbErr::Custom(
                    "db is unavailable".to_string(),
                )),
                expected_code: "INTERNAL_ERROR",
                message_fragment: "module composition is unavailable",
                forbidden_fragment: Some("db is unavailable"),
            },
            Case {
                name: "manifest validation direct mapping",
                error: PlatformCompositionError::Manifest(ManifestError::RequiredModule(
                    "pages".to_string(),
                )),
                expected_code: "BAD_USER_INPUT",
                message_fragment: "required",
                forbidden_fragment: None,
            },
        ];

        for case in cases {
            let mapped = map_platform_composition_error(case.error);
            assert!(
                mapped
                    .message
                    .to_lowercase()
                    .contains(case.message_fragment),
                "message contract drifted for case `{}`",
                case.name
            );
            if let Some(forbidden) = case.forbidden_fragment {
                assert!(
                    !mapped.message.to_lowercase().contains(forbidden),
                    "internal error detail leaked into client message for case `{}`",
                    case.name
                );
            }
            let gql = mapped.extend();
            assert_eq!(
                error_code(&gql).as_deref(),
                Some(case.expected_code),
                "error code contract drifted for case `{}`",
                case.name
            );
            assert!(
                !mapped.message.to_lowercase().contains("rolled back"),
                "error message must not reintroduce partial rollback wording for case `{}`",
                case.name
            );
        }
    }

    #[test]
    fn platform_composition_build_error_matrix_preserves_message_and_code_contract() {
        struct Case {
            name: &'static str,
            error: PlatformCompositionBuildError,
            expected_code: &'static str,
            expected_message_fragment: &'static str,
            forbidden_fragment: Option<&'static str>,
            exact_message: Option<&'static str>,
        }

        let cases = vec![
            Case {
                name: "build enqueue failure",
                error: PlatformCompositionBuildError::Build("enqueue failed".to_string()),
                expected_code: "INTERNAL_ERROR",
                expected_message_fragment: "Module composition build is unavailable",
                forbidden_fragment: Some("enqueue failed"),
                exact_message: None,
            },
            Case {
                name: "manifest validation failure",
                error: PlatformCompositionBuildError::Composition(
                    PlatformCompositionError::Manifest(ManifestError::RequiredModule(
                        "pages".to_string(),
                    )),
                ),
                expected_code: "BAD_USER_INPUT",
                expected_message_fragment: "required",
                forbidden_fragment: None,
                exact_message: None,
            },
            Case {
                name: "serialize failure via composition wrapper",
                error: PlatformCompositionBuildError::Composition(
                    PlatformCompositionError::Serialize("serde exploded".to_string()),
                ),
                expected_code: "INTERNAL_ERROR",
                expected_message_fragment: "Module composition is unavailable",
                forbidden_fragment: Some("serde exploded"),
                exact_message: None,
            },
            Case {
                name: "deserialize failure via composition wrapper",
                error: PlatformCompositionBuildError::Composition(
                    PlatformCompositionError::Deserialize("bad snapshot".to_string()),
                ),
                expected_code: "INTERNAL_ERROR",
                expected_message_fragment: "Module composition is unavailable",
                forbidden_fragment: Some("bad snapshot"),
                exact_message: None,
            },
            Case {
                name: "database failure via composition wrapper",
                error: PlatformCompositionBuildError::Composition(
                    PlatformCompositionError::Database(sea_orm::DbErr::Custom(
                        "db is unavailable".to_string(),
                    )),
                ),
                expected_code: "INTERNAL_ERROR",
                expected_message_fragment: "Module composition is unavailable",
                forbidden_fragment: Some("db is unavailable"),
                exact_message: None,
            },
            Case {
                name: "build path revision conflict",
                error: PlatformCompositionBuildError::Composition(
                    PlatformCompositionError::RevisionConflict {
                        expected: 11,
                        current: 13,
                    },
                ),
                expected_code: "BAD_USER_INPUT",
                expected_message_fragment: "revision conflict",
                forbidden_fragment: None,
                exact_message: Some(
                    "Platform composition revision conflict: expected 11, current 13",
                ),
            },
            Case {
                name: "owner rejects a non-positive expected revision",
                error: PlatformCompositionBuildError::Composition(PlatformCompositionError::Owner(
                    ModuleCompositionError::InvalidExpectedRevision,
                )),
                expected_code: "BAD_USER_INPUT",
                expected_message_fragment: "positive expected revision",
                forbidden_fragment: None,
                exact_message: None,
            },
            Case {
                name: "terminal owner validation receipt",
                error: PlatformCompositionBuildError::Composition(PlatformCompositionError::Owner(
                    ModuleCompositionError::OperationReceipt(rustok_api::PortError::validation(
                        "modules.composition_invalid_mutation",
                        "module selection is invalid",
                    )),
                )),
                expected_code: "BAD_USER_INPUT",
                expected_message_fragment: "module selection is invalid",
                forbidden_fragment: None,
                exact_message: None,
            },
        ];

        for case in cases {
            let mapped = map_platform_composition_build_error(case.error);
            assert!(
                mapped.message.contains(case.expected_message_fragment),
                "message fragment drifted for case `{}`",
                case.name
            );
            if let Some(forbidden) = case.forbidden_fragment {
                assert!(
                    !mapped.message.contains(forbidden),
                    "internal error detail leaked into client message for case `{}`",
                    case.name
                );
            }
            if let Some(exact) = case.exact_message {
                assert_eq!(
                    mapped.message, exact,
                    "exact message drifted for case `{}`",
                    case.name
                );
            }
            let gql = mapped.extend();
            assert_eq!(
                error_code(&gql).as_deref(),
                Some(case.expected_code),
                "error code drifted for case `{}`",
                case.name
            );
        }
    }

    #[test]
    fn platform_composition_build_error_mapping_never_mentions_partial_rollback() {
        let errors = vec![
            PlatformCompositionBuildError::Build("enqueue failed".to_string()),
            PlatformCompositionBuildError::Composition(PlatformCompositionError::Manifest(
                ManifestError::RequiredModule("pages".to_string()),
            )),
            PlatformCompositionBuildError::Composition(PlatformCompositionError::Serialize(
                "serde exploded".to_string(),
            )),
            PlatformCompositionBuildError::Composition(PlatformCompositionError::Deserialize(
                "bad snapshot".to_string(),
            )),
            PlatformCompositionBuildError::Composition(PlatformCompositionError::Database(
                sea_orm::DbErr::Custom("db is unavailable".to_string()),
            )),
            PlatformCompositionBuildError::Composition(
                PlatformCompositionError::RevisionConflict {
                    expected: 1,
                    current: 2,
                },
            ),
        ];

        for error in errors {
            let mapped = map_platform_composition_build_error(error);
            assert!(
                !mapped.message.to_lowercase().contains("rolled back"),
                "platform composition build error contract must not mention partial rollback semantics"
            );
        }
    }

    #[test]
    fn platform_composition_build_wrapper_preserves_composition_mapping_contract() {
        let composition_error_pairs = vec![
            (
                PlatformCompositionError::RevisionConflict {
                    expected: 5,
                    current: 8,
                },
                PlatformCompositionError::RevisionConflict {
                    expected: 5,
                    current: 8,
                },
            ),
            (
                PlatformCompositionError::Manifest(ManifestError::RequiredModule(
                    "pages".to_string(),
                )),
                PlatformCompositionError::Manifest(ManifestError::RequiredModule(
                    "pages".to_string(),
                )),
            ),
            (
                PlatformCompositionError::Serialize("serde exploded".to_string()),
                PlatformCompositionError::Serialize("serde exploded".to_string()),
            ),
            (
                PlatformCompositionError::Deserialize("bad snapshot".to_string()),
                PlatformCompositionError::Deserialize("bad snapshot".to_string()),
            ),
            (
                PlatformCompositionError::Database(sea_orm::DbErr::Custom(
                    "db is unavailable".to_string(),
                )),
                PlatformCompositionError::Database(sea_orm::DbErr::Custom(
                    "db is unavailable".to_string(),
                )),
            ),
        ];

        for (direct_error, wrapped_error) in composition_error_pairs {
            let direct = map_platform_composition_error(direct_error);
            let wrapped = map_platform_composition_build_error(
                PlatformCompositionBuildError::Composition(wrapped_error),
            );

            assert_eq!(
                wrapped.message, direct.message,
                "build-wrapper mapping drifted from direct composition mapping"
            );

            let direct_gql = direct.extend();
            let wrapped_gql = wrapped.extend();
            assert_eq!(
                error_code(&wrapped_gql),
                error_code(&direct_gql),
                "build-wrapper error code drifted from direct composition mapping"
            );
        }
    }

    #[tokio::test]
    async fn validate_custom_fields_applies_defaults() {
        let tenant_id = Uuid::new_v4();
        let db = db_with_definitions(vec![field_definition_model(
            tenant_id,
            "department",
            "text",
            false,
            false,
            Some(serde_json::json!("sales")),
        )])
        .await;

        let result = validate_custom_fields(&db, tenant_id, Some(serde_json::json!({})))
            .await
            .expect("defaults should be applied");

        assert_eq!(result, Some(serde_json::json!({"department": "sales"})));
    }

    #[tokio::test]
    async fn validate_custom_fields_strips_unknown_keys() {
        let tenant_id = Uuid::new_v4();
        let db = db_with_definitions(vec![field_definition_model(
            tenant_id,
            "department",
            "text",
            false,
            false,
            None,
        )])
        .await;

        let result = validate_custom_fields(
            &db,
            tenant_id,
            Some(serde_json::json!({"department": "sales", "unknown": "drop"})),
        )
        .await
        .expect("unknown keys should be stripped");

        assert_eq!(result, Some(serde_json::json!({"department": "sales"})));
    }

    #[tokio::test]
    async fn validate_custom_fields_returns_input_when_schema_empty() {
        let tenant_id = Uuid::new_v4();
        let db = db_with_definitions(Vec::<UserFieldDefinitionActiveModel>::new()).await;
        let payload = Some(serde_json::json!({"nickname": "neo"}));

        let result = validate_custom_fields(&db, tenant_id, payload.clone())
            .await
            .expect("without schema payload should pass through");

        assert_eq!(result, payload);
    }

    #[tokio::test]
    async fn validate_custom_fields_error_contains_field_details() {
        let tenant_id = Uuid::new_v4();
        let db = db_with_definitions(vec![field_definition_model(
            tenant_id, "phone", "text", false, true, None,
        )])
        .await;

        let err = validate_custom_fields(&db, tenant_id, Some(serde_json::json!({})))
            .await
            .expect_err("missing required field must fail");

        let fields = err
            .extensions
            .as_ref()
            .and_then(|extensions| extensions.get("fields"))
            .cloned()
            .and_then(|value| value.into_json().ok())
            .and_then(|value| value.as_array().cloned())
            .unwrap_or_default();
        assert!(!fields.is_empty());
        let first_field = &fields[0];
        let key = first_field
            .get("field_key")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let code = first_field
            .get("error_code")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        assert_eq!(key, "phone");
        assert_eq!(code, "required");
    }
    #[tokio::test]
    async fn validate_custom_fields_applies_defaults_when_input_is_none() {
        let tenant_id = Uuid::new_v4();
        let db = db_with_definitions(vec![field_definition_model(
            tenant_id,
            "department",
            "text",
            false,
            false,
            Some(serde_json::json!("sales")),
        )])
        .await;

        let result = validate_custom_fields(&db, tenant_id, None)
            .await
            .expect("defaults should be applied for empty input");

        assert_eq!(result, Some(serde_json::json!({"department": "sales"})));
    }

    #[tokio::test]
    async fn validate_custom_fields_returns_graphql_error_for_required_field() {
        let tenant_id = Uuid::new_v4();
        let db = db_with_definitions(vec![field_definition_model(
            tenant_id, "phone", "text", false, true, None,
        )])
        .await;

        let err = validate_custom_fields(&db, tenant_id, Some(serde_json::json!({})))
            .await
            .expect_err("missing required field must fail");

        assert!(err.message.contains("Custom field validation failed"));
        let code = err
            .extensions
            .as_ref()
            .and_then(|extensions| extensions.get("code"))
            .cloned()
            .and_then(|value| value.into_json().ok())
            .and_then(|value| value.as_str().map(ToOwned::to_owned))
            .unwrap_or_default();
        assert_eq!(code, "CUSTOM_FIELD_VALIDATION_FAILED");
    }

    #[tokio::test]
    async fn prepare_user_custom_fields_write_splits_localized_values_from_metadata() {
        let tenant_id = Uuid::new_v4();
        let db = db_with_definitions(vec![
            field_definition_model(tenant_id, "nickname", "text", false, false, None),
            field_definition_model(tenant_id, "bio", "text", true, false, None),
        ])
        .await;

        let prepared = prepare_user_custom_fields_write(
            &db,
            tenant_id,
            "ru",
            None,
            None,
            Some(serde_json::json!({"nickname": "neo", "bio": "Привет"})),
        )
        .await
        .expect("custom fields should split successfully");

        assert_eq!(
            prepared.metadata,
            Some(serde_json::json!({"nickname": "neo"}))
        );
        assert_eq!(
            prepared.localized_values,
            Some(serde_json::json!({"bio": "Привет"}))
        );
        assert_eq!(prepared.locale.as_deref(), Some("ru"));
    }
}
