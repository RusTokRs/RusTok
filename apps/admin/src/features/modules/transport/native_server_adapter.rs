use leptos::prelude::*;
#[cfg(feature = "ssr")]
use serde::Serialize;
#[cfg(feature = "ssr")]
use serde::de::DeserializeOwned;

use super::types::*;
use crate::entities::module::{BuildJob, MarketplaceModule, ModuleInfo};
#[cfg(feature = "ssr")]
use crate::shared::api::api_base_url;

#[cfg(feature = "ssr")]
pub async fn registry_governance_get_native<T>(
    path: String,
    token: String,
    tenant: String,
) -> Result<T, ServerFnError>
where
    T: DeserializeOwned,
{
    registry_governance_http_request_native::<(), T>(
        reqwest::Method::GET,
        path,
        token,
        tenant,
        None,
        None,
    )
    .await
}

#[cfg(feature = "ssr")]
static HTTP_CLIENT: std::sync::LazyLock<reqwest::Client> =
    std::sync::LazyLock::new(reqwest::Client::new);

#[cfg(feature = "ssr")]
pub async fn registry_governance_http_request_native<B, T>(
    method: reqwest::Method,
    path: String,
    token: String,
    tenant: String,
    body: Option<&B>,
    idempotency_key: Option<&str>,
) -> Result<T, ServerFnError>
where
    B: Serialize + ?Sized,
    T: DeserializeOwned,
{
    let url = format!(
        "{}{}",
        api_base_url(),
        if path.starts_with('/') {
            path
        } else {
            format!("/{path}")
        }
    );
    let mut request = HTTP_CLIENT
        .request(method, url)
        .bearer_auth(token)
        .header("X-Tenant-ID", tenant);

    if let Some(body) = body {
        request = request.json(body);
        if let Some(key) = idempotency_key {
            request = request.header("Idempotency-Key", key);
        }
    }

    let response = request
        .send()
        .await
        .map_err(|err| ServerFnError::new(err.to_string()))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|err| ServerFnError::new(err.to_string()))?;

    if !status.is_success() {
        return Err(ServerFnError::new(format!(
            "registry governance request failed with status {status}: {text}"
        )));
    }

    serde_json::from_str(&text).map_err(|err| ServerFnError::new(err.to_string()))
}

#[cfg(feature = "ssr")]
#[derive(Clone, Debug, Serialize)]
pub struct RegistryValidationRequestPayload {
    #[serde(rename = "expectedRequestRevision")]
    pub expected_request_revision: i64,
    #[serde(rename = "retryRejected")]
    pub retry_rejected: bool,
    #[serde(rename = "schema_version")]
    pub schema_version: u32,
    #[serde(rename = "dry_run")]
    pub dry_run: bool,
}

#[cfg(feature = "ssr")]
#[derive(Clone, Debug, Serialize)]
pub struct RegistryDecisionRequestPayload {
    #[serde(
        rename = "expectedPublisherId",
        skip_serializing_if = "Option::is_none"
    )]
    pub expected_publisher_id: Option<String>,
    #[serde(
        rename = "expectedRequestRevision",
        skip_serializing_if = "Option::is_none"
    )]
    pub expected_request_revision: Option<i64>,
    #[serde(rename = "schema_version")]
    pub schema_version: u32,
    #[serde(rename = "dry_run")]
    pub dry_run: bool,
    pub reason: Option<String>,
    pub reason_code: Option<String>,
}

#[cfg(feature = "ssr")]
#[derive(Clone, Debug, Serialize)]
pub struct RegistryOwnerTransferPayload {
    #[serde(rename = "expectedRevision")]
    pub expected_revision: i64,
    #[serde(rename = "schema_version")]
    pub schema_version: u32,
    #[serde(rename = "dry_run")]
    pub dry_run: bool,
    pub slug: String,
    #[serde(rename = "new_owner_user_id")]
    pub new_owner_user_id: String,
    pub reason: Option<String>,
    pub reason_code: Option<String>,
}

#[cfg(feature = "ssr")]
#[derive(Clone, Debug, Serialize)]
pub struct RegistryYankPayload {
    #[serde(rename = "expectedRevision")]
    pub expected_revision: i64,
    #[serde(rename = "schema_version")]
    pub schema_version: u32,
    #[serde(rename = "dry_run")]
    pub dry_run: bool,
    pub slug: String,
    pub version: String,
    pub reason: Option<String>,
    pub reason_code: Option<String>,
}

#[cfg(feature = "ssr")]
pub fn server_error(message: impl Into<String>) -> ServerFnError {
    ServerFnError::ServerError(message.into())
}

#[cfg(feature = "ssr")]
#[derive(Clone)]
struct ModulesServerRuntime {
    db: sea_orm::DatabaseConnection,
}

#[cfg(feature = "ssr")]
async fn modules_server_context() -> Result<
    (
        ModulesServerRuntime,
        rustok_api::AuthContext,
        rustok_api::TenantContext,
    ),
    ServerFnError,
> {
    use leptos_axum::extract;
    use rustok_api::Permission;
    use rustok_api::{
        AuthContext, HostRuntimeContext, TenantContext, has_any_effective_permission,
    };

    let auth = extract::<AuthContext>()
        .await
        .map_err(|err| server_error(err.to_string()))?;
    let tenant = extract::<TenantContext>()
        .await
        .map_err(|err| server_error(err.to_string()))?;

    if auth.user_id.is_nil()
        || tenant.id.is_nil()
        || !tenant.is_active
        || auth.tenant_id != tenant.id
    {
        return Err(server_error(
            "Authenticated principal is not bound to the active request tenant",
        ));
    }
    if !has_any_effective_permission(
        &auth.permissions,
        &[
            Permission::MODULES_READ,
            Permission::MODULES_LIST,
            Permission::MODULES_MANAGE,
        ],
    ) {
        return Err(ServerFnError::new(
            "modules:read, modules:list, or modules:manage required",
        ));
    }

    let runtime_ctx = use_context::<HostRuntimeContext>()
        .ok_or_else(|| server_error("module control plane is unavailable"))?;
    Ok((
        ModulesServerRuntime {
            db: runtime_ctx.db_clone(),
        },
        auth,
        tenant,
    ))
}

#[cfg(feature = "ssr")]
pub fn upper_snake(value: &str) -> String {
    value
        .replace('-', "_")
        .split('_')
        .filter(|part| !part.is_empty())
        .map(|part| part.to_ascii_uppercase())
        .collect::<Vec<_>>()
        .join("_")
}

#[cfg(feature = "ssr")]
async fn effective_module_policy_view_native(
    tenant_id: uuid::Uuid,
) -> Result<rustok_api::ModuleEffectivePolicyView, ServerFnError> {
    use leptos::prelude::expect_context;
    use rustok_api::HostRuntimeContext;

    let runtime_ctx = expect_context::<HostRuntimeContext>();
    let reader = runtime_ctx
        .shared_get::<rustok_modules::SharedModuleEffectivePolicyReader>()
        .ok_or_else(|| server_error("effective module policy reader is not configured"))?;

    reader
        .0
        .resolve(tenant_id)
        .await
        .map_err(|_| server_error("effective module policy is unavailable"))
}

#[cfg(feature = "ssr")]
async fn static_installed_modules_native()
-> Result<Vec<rustok_api::StaticInstalledModuleView>, ServerFnError> {
    use leptos::prelude::expect_context;
    use rustok_api::HostRuntimeContext;

    let runtime_ctx = expect_context::<HostRuntimeContext>();
    let reader = runtime_ctx
        .shared_get::<rustok_modules::SharedStaticInstalledModuleReader>()
        .ok_or_else(|| server_error("static installed module reader is not configured"))?;

    reader
        .0
        .list()
        .await
        .map_err(|_| server_error("static installed module projection is unavailable"))
}

#[cfg(feature = "ssr")]
async fn static_module_registry_views_native(
    query: rustok_modules::StaticModuleRegistryQuery,
) -> Result<Vec<rustok_api::StaticModuleRegistryView>, ServerFnError> {
    use leptos::prelude::expect_context;
    use rustok_api::HostRuntimeContext;

    let runtime_ctx = expect_context::<HostRuntimeContext>();
    let reader = runtime_ctx
        .shared_get::<rustok_modules::SharedStaticModuleRegistryReader>()
        .ok_or_else(|| server_error("static module registry reader is not configured"))?;

    reader
        .0
        .list(query)
        .await
        .map_err(|_| server_error("static module registry projection is unavailable"))
}

#[cfg(feature = "ssr")]
async fn static_tenant_module_views_native(
    tenant_id: uuid::Uuid,
    limit: u32,
) -> Result<Vec<rustok_api::StaticTenantModuleView>, ServerFnError> {
    use leptos::prelude::expect_context;
    use rustok_api::HostRuntimeContext;

    let runtime_ctx = expect_context::<HostRuntimeContext>();
    let reader = runtime_ctx
        .shared_get::<rustok_modules::SharedStaticModuleLifecycleReader>()
        .ok_or_else(|| server_error("static module lifecycle reader is not configured"))?;

    reader
        .0
        .static_tenant_module_views(tenant_id, limit)
        .await
        .map_err(|_| server_error("static tenant lifecycle projection is unavailable"))
}

#[cfg(feature = "ssr")]
fn marketplace_catalog_handle()
-> Result<rustok_modules::SharedModuleMarketplaceCatalog, ServerFnError> {
    use leptos::prelude::expect_context;
    use rustok_api::HostRuntimeContext;

    expect_context::<HostRuntimeContext>()
        .shared_get::<rustok_modules::SharedModuleMarketplaceCatalog>()
        .ok_or_else(|| server_error("module marketplace catalog handle is not configured"))
}

#[cfg(feature = "ssr")]
fn map_transition_service_error_native(
    error: rustok_modules::ModuleTransitionServiceError,
) -> ServerFnError {
    use rustok_modules::ModuleTransitionServiceError;

    match error {
        ModuleTransitionServiceError::NotFound(_) => {
            ServerFnError::new("CHECKPOINT_NOT_FOUND: Transition checkpoint not found")
        }
        ModuleTransitionServiceError::AuthorizationDenied => ServerFnError::new(
            "PERMISSION_DENIED: Permission denied for the module transition scope",
        ),
        ModuleTransitionServiceError::InvalidCommand(message) => {
            ServerFnError::new(format!("BAD_USER_INPUT: {message}"))
        }
        ModuleTransitionServiceError::RevisionConflict { expected, current } => {
            ServerFnError::new(format!(
                "REVISION_CONFLICT: Transition revision conflict: expected {expected}, current {current}"
            ))
        }
        ModuleTransitionServiceError::IdempotencyConflict => ServerFnError::new(
            "IDEMPOTENCY_CONFLICT: Idempotency key was used for a different transition command",
        ),
        ModuleTransitionServiceError::OperationInProgress => {
            ServerFnError::new("OPERATION_IN_PROGRESS: Transition command is already in progress")
        }
        ModuleTransitionServiceError::Coordinator(error) => {
            ServerFnError::new(format!("TRANSITION_COORDINATOR_ERROR: {error}"))
        }
        ModuleTransitionServiceError::Store(_) | ModuleTransitionServiceError::Outbox(_) => {
            ServerFnError::new("TRANSITION_UNAVAILABLE: Transition owner service is unavailable")
        }
    }
}

#[cfg(feature = "ssr")]
fn map_artifact_installation_error_native(
    error: rustok_modules::ModuleInstallationError,
) -> ServerFnError {
    match error {
        rustok_modules::ModuleInstallationError::AdmissionRevisionConflict(msg) => {
            server_error(format!("REVISION_CONFLICT: {msg}"))
        }
        rustok_modules::ModuleInstallationError::Store(_) => {
            server_error("SERVICE_UNAVAILABLE: Module installation store is unavailable")
        }
        other => server_error(format!("BAD_USER_INPUT: {other}")),
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/module-transition-checkpoint")]
pub async fn module_transition_checkpoint_native(
    operation_id: String,
) -> Result<Option<rustok_api::ModuleTransitionCheckpointView>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let operation_id = uuid::Uuid::parse_str(&operation_id)
            .map_err(|_| server_error("BAD_USER_INPUT: operation_id must be a UUID"))?;
        let (app_ctx, _auth, tenant) = modules_server_context().await?;
        rustok_modules::ModuleControlPlane::new(app_ctx.db)
            .transitions()
            .checkpoint(operation_id, Some(tenant.id))
            .await
            .map(|checkpoint| checkpoint.map(rustok_api::ModuleTransitionCheckpointView::from))
            .map_err(map_transition_service_error_native)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = operation_id;
        Err(ServerFnError::new(
            "admin/module-transition-checkpoint requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/active-module-transitions")]
pub async fn active_module_transitions_native()
-> Result<Vec<rustok_api::ModuleTransitionCheckpointView>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (app_ctx, _auth, tenant) = modules_server_context().await?;
        rustok_modules::ModuleControlPlane::new(app_ctx.db)
            .transitions()
            .active_checkpoints(Some(tenant.id))
            .await
            .map(|checkpoints| {
                checkpoints
                    .into_iter()
                    .map(rustok_api::ModuleTransitionCheckpointView::from)
                    .collect()
            })
            .map_err(map_transition_service_error_native)
    }
    #[cfg(not(feature = "ssr"))]
    {
        Err(ServerFnError::new(
            "admin/active-module-transitions requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/module-retention-holds")]
pub async fn module_retention_holds_native()
-> Result<Vec<rustok_api::ModuleRetentionHoldView>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (app_ctx, _auth, tenant) = modules_server_context().await?;
        rustok_modules::ModuleControlPlane::new(app_ctx.db)
            .transitions()
            .retention_holds(Some(tenant.id))
            .await
            .map(|holds| {
                holds
                    .into_iter()
                    .map(rustok_api::ModuleRetentionHoldView::from)
                    .collect()
            })
            .map_err(map_transition_service_error_native)
    }
    #[cfg(not(feature = "ssr"))]
    {
        Err(ServerFnError::new(
            "admin/module-retention-holds requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/finalize-module-transition")]
pub async fn finalize_module_transition_native(
    operation_id: String,
    expected_revision: i64,
    idempotency_key: String,
) -> Result<rustok_api::ModuleTransitionCheckpointView, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::{Permission, has_effective_permission};

        let operation_id = uuid::Uuid::parse_str(&operation_id)
            .map_err(|_| server_error("BAD_USER_INPUT: operation_id must be a UUID"))?;
        let idempotency_key = uuid::Uuid::parse_str(&idempotency_key)
            .map_err(|_| server_error("BAD_USER_INPUT: idempotency_key must be a UUID"))?;
        if operation_id.is_nil() || idempotency_key.is_nil() || expected_revision <= 0 {
            return Err(server_error(
                "BAD_USER_INPUT: Transition finalization requires non-nil operation and idempotency identities plus a positive expected revision",
            ));
        }

        let (app_ctx, auth, tenant) = modules_server_context().await?;
        if !has_effective_permission(&auth.permissions, &Permission::MODULES_MANAGE) {
            return Err(server_error(
                "PERMISSION_DENIED: modules:manage required for transition finalization",
            ));
        }
        let receipt = rustok_modules::ModuleControlPlane::new(app_ctx.db)
            .transitions()
            .finalize(rustok_modules::ModuleTransitionFinalizeCommand {
                operation_id,
                expected_revision: u64::try_from(expected_revision).map_err(|_| {
                    server_error(
                        "BAD_USER_INPUT: Transition revision is outside the supported range",
                    )
                })?,
                context: rustok_modules::ModuleCommandContext {
                    actor_id: auth.user_id,
                    tenant_id: Some(tenant.id),
                    trace_id: format!("leptos:{idempotency_key}"),
                    correlation_id: idempotency_key,
                    idempotency_key,
                },
                actor_can_manage_modules: true,
            })
            .await
            .map_err(map_transition_service_error_native)?;
        Ok(receipt.checkpoint.into())
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (operation_id, expected_revision, idempotency_key);
        Err(ServerFnError::new(
            "admin/finalize-module-transition requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/rollback-tenant-artifact")]
pub async fn rollback_tenant_artifact_native(
    installation_id: String,
    expected_revision: i64,
    reason: String,
    target_capability_grant_revision: i64,
    idempotency_key: String,
) -> Result<rustok_api::ArtifactRollbackView, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::{Permission, has_effective_permission};

        let installation_id_uuid = uuid::Uuid::parse_str(&installation_id)
            .map_err(|_| server_error("BAD_USER_INPUT: installation_id must be a UUID"))?;
        let idempotency_key_uuid = uuid::Uuid::parse_str(&idempotency_key)
            .map_err(|_| server_error("BAD_USER_INPUT: idempotency_key must be a UUID"))?;
        let trimmed_reason = reason.trim().to_string();
        if installation_id_uuid.is_nil()
            || idempotency_key_uuid.is_nil()
            || expected_revision <= 0
            || target_capability_grant_revision <= 0
            || trimmed_reason.is_empty()
        {
            return Err(server_error(
                "BAD_USER_INPUT: Rollback requires non-nil installation and idempotency identities, positive revisions, and a non-empty reason",
            ));
        }

        let (app_ctx, auth, tenant) = modules_server_context().await?;
        if !has_effective_permission(&auth.permissions, &Permission::MODULES_MANAGE) {
            return Err(server_error(
                "PERMISSION_DENIED: modules:manage required for tenant artifact rollback",
            ));
        }

        let expected_revision_u64 = u64::try_from(expected_revision).map_err(|_| {
            server_error("BAD_USER_INPUT: expected_revision is outside the supported range")
        })?;
        let target_grant_rev_u64 = u64::try_from(target_capability_grant_revision)
            .map_err(|_| server_error("BAD_USER_INPUT: target_capability_grant_revision is outside the supported range"))?;

        let result = rustok_modules::ModuleControlPlane::new(app_ctx.db)
            .installation()
            .rollback_artifact(rustok_modules::ArtifactRollbackRequest {
                installation_id: installation_id_uuid,
                scope: rustok_modules::ModuleInstallationScope::Tenant {
                    tenant_id: tenant.id,
                },
                expected_revision: expected_revision_u64,
                context: rustok_modules::ModuleCommandContext {
                    actor_id: auth.user_id,
                    tenant_id: Some(tenant.id),
                    trace_id: format!("leptos:{idempotency_key}"),
                    correlation_id: idempotency_key_uuid,
                    idempotency_key: idempotency_key_uuid,
                },
                reason: trimmed_reason,
                target_capability_grant_revision: target_grant_rev_u64,
            })
            .await
            .map_err(map_artifact_installation_error_native)?;

        Ok(rustok_api::ArtifactRollbackView {
            operation_id: result.operation_id.to_string(),
            source_installation_id: result.source_installation_id.to_string(),
            target_installation_id: result.target_installation_id.to_string(),
            // Saturate instead of collapsing to 0: this codebase rejects
            // revisions <= 0 as invalid, so an overflow must not render as one.
            source_revision: i64::try_from(result.source_revision).unwrap_or(i64::MAX),
            target_revision: i64::try_from(result.target_revision).unwrap_or(i64::MAX),
        })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (
            installation_id,
            expected_revision,
            reason,
            target_capability_grant_revision,
            idempotency_key,
        );
        Err(ServerFnError::new(
            "admin/rollback-tenant-artifact requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/rollback-module-transition")]
pub async fn rollback_module_transition_native(
    operation_id: String,
    expected_revision: i64,
    reason: String,
    idempotency_key: String,
) -> Result<rustok_api::ArtifactRollbackView, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::{Permission, has_effective_permission};

        let operation_id_uuid = uuid::Uuid::parse_str(&operation_id)
            .map_err(|_| server_error("BAD_USER_INPUT: operation_id must be a UUID"))?;
        let idempotency_key_uuid = uuid::Uuid::parse_str(&idempotency_key)
            .map_err(|_| server_error("BAD_USER_INPUT: idempotency_key must be a UUID"))?;
        let expected_checkpoint_revision = u64::try_from(expected_revision)
            .ok()
            .filter(|revision| *revision > 0)
            .ok_or_else(|| {
                server_error("BAD_USER_INPUT: rollback requires a positive checkpoint revision")
            })?;
        let trimmed_reason = reason.trim().to_string();
        if operation_id_uuid.is_nil() || idempotency_key_uuid.is_nil() || trimmed_reason.is_empty()
        {
            return Err(server_error(
                "BAD_USER_INPUT: Transition rollback requires non-nil operation and idempotency identities plus a non-empty reason",
            ));
        }

        let (app_ctx, auth, tenant) = modules_server_context().await?;
        if !has_effective_permission(&auth.permissions, &Permission::MODULES_MANAGE) {
            return Err(server_error(
                "PERMISSION_DENIED: modules:manage required for transition rollback",
            ));
        }

        let result = rustok_modules::ModuleControlPlane::new(app_ctx.db)
            .installation()
            .rollback_transition_operation(rustok_modules::TransitionRollbackRequest {
                operation_id: operation_id_uuid,
                expected_checkpoint_revision: Some(expected_checkpoint_revision),
                scope: rustok_modules::ModuleInstallationScope::Tenant {
                    tenant_id: tenant.id,
                },
                context: rustok_modules::ModuleCommandContext {
                    actor_id: auth.user_id,
                    tenant_id: Some(tenant.id),
                    trace_id: format!("leptos:{idempotency_key}"),
                    correlation_id: idempotency_key_uuid,
                    idempotency_key: idempotency_key_uuid,
                },
                reason: trimmed_reason,
            })
            .await
            .map_err(map_artifact_installation_error_native)?;

        Ok(rustok_api::ArtifactRollbackView {
            operation_id: result.operation_id.to_string(),
            source_installation_id: result.source_installation_id.to_string(),
            target_installation_id: result.target_installation_id.to_string(),
            // Saturate instead of collapsing to 0: this codebase rejects
            // revisions <= 0 as invalid, so an overflow must not render as one.
            source_revision: i64::try_from(result.source_revision).unwrap_or(i64::MAX),
            target_revision: i64::try_from(result.target_revision).unwrap_or(i64::MAX),
        })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (operation_id, expected_revision, reason, idempotency_key);
        Err(ServerFnError::new(
            "admin/rollback-module-transition requires the `ssr` feature",
        ))
    }
}

#[server(
    prefix = "/api/fn",
    endpoint = "admin/module-navigation-slugs",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
pub async fn module_navigation_slugs_native() -> Result<Vec<String>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos_axum::extract;
        use rustok_api::{AuthContext, TenantContext};

        let scope = extract::<rustok_api::request::NativeReadScope>()
            .await
            .map_err(|_| server_error("Native read authority is unavailable"))?;
        scope
            .read(async {
                let auth = extract::<AuthContext>()
                    .await
                    .map_err(|err| server_error(err.to_string()))?;
                let tenant = extract::<TenantContext>()
                    .await
                    .map_err(|err| server_error(err.to_string()))?;
                if auth.user_id.is_nil() || tenant.id.is_nil() || auth.tenant_id != tenant.id {
                    return Err(server_error(
                        "module navigation requires an authenticated tenant",
                    ));
                }
                // This is the same owner decision as operator inspection, but do not
                // disclose disabled module identities, denial reasons, or revisions.
                effective_module_policy_view_native(tenant.id)
                    .await
                    .map(|policy| policy.enabled_module_slugs())
            })
            .await
            .map_err(|_| server_error("Native read authority is unavailable"))?
    }
    #[cfg(not(feature = "ssr"))]
    {
        Err(ServerFnError::new(
            "admin/module-navigation-slugs requires the `ssr` feature",
        ))
    }
}

/// Independent document-policy observation. This is not the operator
/// inventory endpoint and never publishes raw owner generations or denial reasons.
#[server(
    prefix = "/api/fn",
    endpoint = "admin/document-module-policy",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
pub async fn document_module_policy_native(
    nonce: String,
) -> Result<rustok_api::module_policy::ModuleDocumentPolicyProjection, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos_axum::extract;
        use rustok_api::module_policy::{
            ModuleDocumentPolicyProjection, SharedModuleEffectivePolicyReader,
        };
        use rustok_api::{AuthContext, AuthPrincipalContext, HostRuntimeContext, TenantContext};

        let response = use_context::<leptos_axum::ResponseOptions>()
            .ok_or_else(|| server_error("Document policy response is unavailable"))?;
        response.insert_header(
            axum::http::header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("private, no-store"),
        );
        if !ModuleDocumentPolicyProjection::valid_nonce(&nonce) {
            return Err(server_error("Invalid document nonce"));
        }
        let scope = extract::<rustok_api::request::NativeReadScope>()
            .await
            .map_err(|_| server_error("Native read authority is unavailable"))?;
        scope
            .read(async {
                let auth = extract::<AuthContext>()
                    .await
                    .map_err(|_| server_error("Authentication required"))?;
                let principal = extract::<AuthPrincipalContext>()
                    .await
                    .map_err(|_| server_error("Authentication required"))?;
                let tenant = extract::<TenantContext>()
                    .await
                    .map_err(|_| server_error("Authenticated tenant required"))?;
                if !principal.kind.is_direct_user()
                    || auth.user_id.is_nil()
                    || auth.session_id.is_nil()
                    || tenant.id.is_nil()
                    || auth.tenant_id != tenant.id
                    || !tenant.is_active
                {
                    return Err(server_error(
                        "Document policy requires an authenticated direct tenant",
                    ));
                }
                let reader = expect_context::<HostRuntimeContext>()
                    .shared_get::<SharedModuleEffectivePolicyReader>()
                    .ok_or_else(|| server_error("Effective document policy is unavailable"))?;
                reader
                    .0
                    .resolve_document_policy(tenant.id, &nonce)
                    .await
                    .map_err(|_| server_error("Effective document policy is unavailable"))
            })
            .await
            .map_err(|_| server_error("Native read authority is unavailable"))?
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = nonce;
        Err(ServerFnError::new(
            "admin/document-module-policy requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/module-registry")]
pub async fn list_module_registry_native(
    request: rustok_api::module_registry_contract::ModuleInventoryPageRequest,
) -> Result<rustok_api::module_registry_contract::ModuleInventoryPage<ModuleInfo>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos_axum::extract;
        use rustok_api::module_registry_contract::module_inventory_page;
        let (_app_ctx, _auth, tenant) = modules_server_context().await?;
        request
            .validate()
            .map_err(|error| server_error(error.to_string()))?;
        let request_context = extract::<rustok_api::RequestContext>()
            .await
            .map_err(|error| server_error(error.to_string()))?;
        let rows = static_module_registry_views_native(rustok_modules::StaticModuleRegistryQuery {
            tenant_id: tenant.id,
            preferred_locale: request_context.locale,
            fallback_locale: tenant.default_locale,
        })
        .await?;
        module_inventory_page(tenant.id, "module_registry", request, rows, |row| {
            &row.module_slug
        })
        .map_err(|error| server_error(error.to_string()))
    }
    #[cfg(not(feature = "ssr"))]
    {
        Err(ServerFnError::new(
            "admin/module-registry requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/installed-modules")]
pub async fn list_installed_modules_native(
    request: rustok_api::module_registry_contract::ModuleInventoryPageRequest,
) -> Result<
    rustok_api::module_registry_contract::ModuleInventoryPage<
        rustok_api::StaticInstalledModuleView,
    >,
    ServerFnError,
> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::module_registry_contract::module_inventory_page;
        let (_app_ctx, _auth, tenant) = modules_server_context().await?;
        request
            .validate()
            .map_err(|error| server_error(error.to_string()))?;
        let rows = static_installed_modules_native().await?;
        module_inventory_page(tenant.id, "installed_modules", request, rows, |row| {
            &row.slug
        })
        .map_err(|error| server_error(error.to_string()))
    }
    #[cfg(not(feature = "ssr"))]
    {
        Err(ServerFnError::new(
            "admin/installed-modules requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/list-tenant-modules")]
pub async fn list_tenant_modules_native(
    request: rustok_api::module_registry_contract::ModuleInventoryPageRequest,
) -> Result<
    rustok_api::module_registry_contract::ModuleInventoryPage<rustok_api::StaticTenantModuleView>,
    ServerFnError,
> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::module_registry_contract::MODULE_INVENTORY_SCAN_LIMIT;
        use rustok_api::module_registry_contract::module_inventory_page;
        let (_app_ctx, _auth, tenant) = modules_server_context().await?;
        request
            .validate()
            .map_err(|error| server_error(error.to_string()))?;
        let rows =
            static_tenant_module_views_native(tenant.id, MODULE_INVENTORY_SCAN_LIMIT).await?;
        module_inventory_page(tenant.id, "tenant_modules", request, rows, |row| {
            &row.module_slug
        })
        .map_err(|error| server_error(error.to_string()))
    }
    #[cfg(not(feature = "ssr"))]
    {
        Err(ServerFnError::new(
            "admin/list-tenant-modules requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/marketplace")]
pub async fn list_marketplace_modules_native(
    search: Option<String>,
    category: Option<String>,
    tag: Option<String>,
    source: Option<String>,
    trust_level: Option<String>,
    only_compatible: Option<bool>,
    installed_only: Option<bool>,
) -> Result<Vec<MarketplaceModule>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (_app_ctx, _auth, tenant) = modules_server_context().await?;
        let request_context = leptos_axum::extract::<rustok_api::RequestContext>()
            .await
            .map_err(|err| server_error(err.to_string()))?;
        marketplace_catalog_handle()?
            .0
            .list(rustok_modules::ModuleMarketplaceQuery {
                search,
                category,
                tag,
                source,
                trust_level,
                only_compatible: only_compatible.unwrap_or(true),
                installed_only: installed_only.unwrap_or(false),
                preferred_locale: Some(request_context.locale),
                fallback_locale: Some(tenant.default_locale),
                limit: 100,
            })
            .await
            .map_err(|err| server_error(err.to_string()))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (
            search,
            category,
            tag,
            source,
            trust_level,
            only_compatible,
            installed_only,
        );
        Err(ServerFnError::new(
            "admin/marketplace requires the ssr feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/marketplace-module")]
pub async fn marketplace_module_native(
    slug: String,
) -> Result<Option<MarketplaceModule>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (_app_ctx, auth, tenant) = modules_server_context().await?;
        let request_context = leptos_axum::extract::<rustok_api::RequestContext>()
            .await
            .map_err(|err| server_error(err.to_string()))?;
        let viewer = rustok_modules::ModuleMarketplaceViewer::from_authenticated_facts(
            auth.tenant_id,
            auth.user_id,
            auth.session_id,
            &auth.grant_type,
            auth.client_id,
            &auth.permissions,
        );
        marketplace_catalog_handle()?
            .0
            .get(
                &slug,
                viewer,
                Some(request_context.locale),
                Some(tenant.default_locale),
            )
            .await
            .map_err(|err| server_error(err.to_string()))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = slug;
        Err(ServerFnError::new(
            "admin/marketplace-module requires the ssr feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/marketplace-registry-freshness")]
pub async fn marketplace_registry_freshness_native()
-> Result<Vec<rustok_api::MarketplaceRegistryFreshness>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::{Permission, has_effective_permission};

        let (_app_ctx, auth, _tenant) = modules_server_context().await?;
        if !has_effective_permission(&auth.permissions, &Permission::MODULES_MANAGE) {
            return Err(server_error("modules:manage required"));
        }
        Ok(marketplace_catalog_handle()?.0.registry_freshness())
    }
    #[cfg(not(feature = "ssr"))]
    {
        Err(ServerFnError::new(
            "admin/marketplace-registry-freshness requires the ssr feature",
        ))
    }
}

/// Host-global build data is not tenant module inventory. Both native build
/// readers require the same typed host read authority as GraphQL.
#[cfg(feature = "ssr")]
async fn platform_build_control_native() -> Result<rustok_build::SharedBuildControl, ServerFnError>
{
    use rustok_api::{
        HOST_AUTHORITY_REQUIRED, HostAuthority, HostAuthorityContext, HostRuntimeContext,
    };
    let authority = leptos_axum::extract::<HostAuthorityContext>()
        .await
        .map_err(|_| server_error(HOST_AUTHORITY_REQUIRED))?;
    if !authority.allows(HostAuthority::Read) {
        return Err(server_error(HOST_AUTHORITY_REQUIRED));
    }
    use_context::<HostRuntimeContext>()
        .and_then(|runtime| runtime.shared_get::<rustok_build::SharedBuildControl>())
        .ok_or_else(|| server_error("Platform build control is unavailable"))
}

#[server(prefix = "/api/fn", endpoint = "admin/active-build")]
pub async fn active_build_native() -> Result<Option<BuildJob>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let build_control = platform_build_control_native().await?;
        let build = build_control
            .0
            .active_build()
            .await
            .map_err(|_| server_error("Platform active build is unavailable"))?;
        Ok(build)
    }
    #[cfg(not(feature = "ssr"))]
    {
        Err(ServerFnError::new(
            "admin/active-build requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/build-history")]
pub async fn build_history_native(limit: i32, offset: i32) -> Result<Vec<BuildJob>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let build_control = platform_build_control_native().await?;
        let limit = u64::try_from(limit.clamp(1, 100))
            .map_err(|_| server_error("invalid build history limit"))?;
        let offset = u64::try_from(offset.max(0))
            .map_err(|_| server_error("invalid build history offset"))?;
        build_control
            .0
            .list_builds_page(limit, offset)
            .await
            .map_err(|_| server_error("Platform build history is unavailable"))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (limit, offset);
        Err(ServerFnError::new(
            "admin/build-history requires the `ssr` feature",
        ))
    }
}

#[server(
    prefix = "/api/fn",
    endpoint = "admin/registry-fetch-publish-request-status"
)]
pub async fn fetch_registry_publish_request_status_native(
    token: String,
    tenant: String,
    request_id: String,
) -> Result<RegistryPublishStatus, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        registry_governance_get_native(format!("/v2/catalog/publish/{request_id}"), token, tenant)
            .await
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (token, tenant, request_id);
        Err(ServerFnError::new(
            "admin/registry-fetch-publish-request-status requires the `ssr` feature",
        ))
    }
}

#[server(
    prefix = "/api/fn",
    endpoint = "admin/registry-validate-publish-request"
)]
pub async fn validate_registry_publish_request_native(
    token: String,
    tenant: String,
    validation: RegistryPublishValidationInput,
) -> Result<RegistryMutationResult, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        registry_governance_http_request_native(
            reqwest::Method::POST,
            format!("/v2/catalog/publish/{}/validate", validation.request_id),
            token,
            tenant,
            Some(&RegistryValidationRequestPayload {
                expected_request_revision: validation.expected_revision,
                retry_rejected: validation.retry_rejected,
                schema_version: REGISTRY_MUTATION_SCHEMA_VERSION,
                dry_run: validation.dry_run,
            }),
            Some(&validation.idempotency_key),
        )
        .await
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (token, tenant, validation);
        Err(ServerFnError::new(
            "admin/registry-validate-publish-request requires the `ssr` feature",
        ))
    }
}

#[server(
    prefix = "/api/fn",
    endpoint = "admin/registry-approve-publish-request"
)]
pub async fn approve_registry_publish_request_native(
    token: String,
    tenant: String,
    review: RegistryPublishReviewInput,
) -> Result<RegistryMutationResult, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        registry_governance_http_request_native(
            reqwest::Method::POST,
            format!("/v2/catalog/publish/{}/approve", review.request_id),
            token,
            tenant,
            Some(&RegistryDecisionRequestPayload {
                expected_request_revision: Some(review.expected_revision),
                expected_publisher_id: review.expected_publisher_id,
                schema_version: REGISTRY_MUTATION_SCHEMA_VERSION,
                dry_run: review.dry_run,
                reason: Some(review.reason),
                reason_code: Some(review.reason_code),
            }),
            Some(&review.idempotency_key),
        )
        .await
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (token, tenant, review);
        Err(ServerFnError::new(
            "admin/registry-approve-publish-request requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/registry-reject-publish-request")]
pub async fn reject_registry_publish_request_native(
    token: String,
    tenant: String,
    review: RegistryPublishReviewInput,
) -> Result<RegistryMutationResult, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        registry_governance_http_request_native(
            reqwest::Method::POST,
            format!("/v2/catalog/publish/{}/reject", review.request_id),
            token,
            tenant,
            Some(&RegistryDecisionRequestPayload {
                expected_request_revision: Some(review.expected_revision),
                expected_publisher_id: review.expected_publisher_id,
                schema_version: REGISTRY_MUTATION_SCHEMA_VERSION,
                dry_run: review.dry_run,
                reason: Some(review.reason),
                reason_code: Some(review.reason_code),
            }),
            Some(&review.idempotency_key),
        )
        .await
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (token, tenant, review);
        Err(ServerFnError::new(
            "admin/registry-reject-publish-request requires the `ssr` feature",
        ))
    }
}

#[server(
    prefix = "/api/fn",
    endpoint = "admin/registry-request-changes-publish-request"
)]
pub async fn request_changes_registry_publish_request_native(
    token: String,
    tenant: String,
    review: RegistryPublishReviewInput,
) -> Result<RegistryMutationResult, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        registry_governance_http_request_native(
            reqwest::Method::POST,
            format!("/v2/catalog/publish/{}/request-changes", review.request_id),
            token,
            tenant,
            Some(&RegistryDecisionRequestPayload {
                expected_request_revision: Some(review.expected_revision),
                expected_publisher_id: review.expected_publisher_id,
                schema_version: REGISTRY_MUTATION_SCHEMA_VERSION,
                dry_run: review.dry_run,
                reason: Some(review.reason),
                reason_code: Some(review.reason_code),
            }),
            Some(&review.idempotency_key),
        )
        .await
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (token, tenant, review);
        Err(ServerFnError::new(
            "admin/registry-request-changes-publish-request requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/registry-hold-publish-request")]
pub async fn hold_registry_publish_request_native(
    token: String,
    tenant: String,
    review: RegistryPublishReviewInput,
) -> Result<RegistryMutationResult, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        registry_governance_http_request_native(
            reqwest::Method::POST,
            format!("/v2/catalog/publish/{}/hold", review.request_id),
            token,
            tenant,
            Some(&RegistryDecisionRequestPayload {
                expected_request_revision: Some(review.expected_revision),
                expected_publisher_id: review.expected_publisher_id,
                schema_version: REGISTRY_MUTATION_SCHEMA_VERSION,
                dry_run: review.dry_run,
                reason: Some(review.reason),
                reason_code: Some(review.reason_code),
            }),
            Some(&review.idempotency_key),
        )
        .await
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (token, tenant, review);
        Err(ServerFnError::new(
            "admin/registry-hold-publish-request requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/registry-resume-publish-request")]
pub async fn resume_registry_publish_request_native(
    token: String,
    tenant: String,
    review: RegistryPublishReviewInput,
) -> Result<RegistryMutationResult, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        registry_governance_http_request_native(
            reqwest::Method::POST,
            format!("/v2/catalog/publish/{}/resume", review.request_id),
            token,
            tenant,
            Some(&RegistryDecisionRequestPayload {
                expected_request_revision: Some(review.expected_revision),
                expected_publisher_id: review.expected_publisher_id,
                schema_version: REGISTRY_MUTATION_SCHEMA_VERSION,
                dry_run: review.dry_run,
                reason: Some(review.reason),
                reason_code: Some(review.reason_code),
            }),
            Some(&review.idempotency_key),
        )
        .await
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (token, tenant, review);
        Err(ServerFnError::new(
            "admin/registry-resume-publish-request requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/registry-transfer-owner")]
pub async fn transfer_registry_owner_native(
    token: String,
    tenant: String,
    review: RegistryOwnerReviewInput,
) -> Result<RegistryMutationResult, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        registry_governance_http_request_native(
            reqwest::Method::POST,
            "/v2/catalog/owner-transfer".to_string(),
            token,
            tenant,
            Some(&RegistryOwnerTransferPayload {
                expected_revision: review.expected_revision,
                schema_version: REGISTRY_MUTATION_SCHEMA_VERSION,
                dry_run: review.dry_run,
                slug: review.slug,
                new_owner_user_id: review.new_owner_user_id,
                reason: Some(review.reason),
                reason_code: Some(review.reason_code),
            }),
            Some(&review.idempotency_key),
        )
        .await
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (token, tenant, review);
        Err(ServerFnError::new(
            "admin/registry-transfer-owner requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/registry-yank-release")]
pub async fn yank_registry_release_native(
    token: String,
    tenant: String,
    review: RegistryReleaseReviewInput,
) -> Result<RegistryMutationResult, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        registry_governance_http_request_native(
            reqwest::Method::POST,
            "/v2/catalog/yank".to_string(),
            token,
            tenant,
            Some(&RegistryYankPayload {
                expected_revision: review.expected_revision,
                schema_version: REGISTRY_MUTATION_SCHEMA_VERSION,
                dry_run: review.dry_run,
                slug: review.slug,
                version: review.version,
                reason: Some(review.reason),
                reason_code: Some(review.reason_code),
            }),
            Some(&review.idempotency_key),
        )
        .await
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (token, tenant, review);
        Err(ServerFnError::new(
            "admin/registry-yank-release requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/registry-unyank-release")]
pub async fn unyank_registry_release_native(
    token: String,
    tenant: String,
    review: RegistryReleaseReviewInput,
) -> Result<RegistryMutationResult, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        registry_governance_http_request_native(
            reqwest::Method::POST,
            "/v2/catalog/unyank".to_string(),
            token,
            tenant,
            Some(&RegistryYankPayload {
                expected_revision: review.expected_revision,
                schema_version: REGISTRY_MUTATION_SCHEMA_VERSION,
                dry_run: review.dry_run,
                slug: review.slug,
                version: review.version,
                reason: Some(review.reason),
                reason_code: Some(review.reason_code),
            }),
            Some(&review.idempotency_key),
        )
        .await
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (token, tenant, review);
        Err(ServerFnError::new(
            "admin/registry-unyank-release requires the `ssr` feature",
        ))
    }
}

#[cfg(all(test, feature = "ssr"))]
mod authority_tests {
    use super::*;
    use rustok_api::{
        AuthContext, AuthContextExtension, HOST_AUTHORITY_REQUIRED, HostAuthorityContext,
        Permission, TenantContext, TenantContextExtension,
    };

    #[tokio::test]
    async fn native_module_context_rejects_foreign_or_inactive_tenant_before_owner_lookup() {
        let tenant_id = uuid::Uuid::new_v4();
        for (auth_tenant, active, expected) in [
            (
                uuid::Uuid::new_v4(),
                true,
                "Authenticated principal is not bound to the active request tenant",
            ),
            (
                tenant_id,
                false,
                "Authenticated principal is not bound to the active request tenant",
            ),
            (tenant_id, true, "module control plane is unavailable"),
        ] {
            let (mut parts, _) = axum::http::Request::new(()).into_parts();
            parts.extensions.insert(AuthContextExtension(AuthContext {
                user_id: uuid::Uuid::new_v4(),
                session_id: uuid::Uuid::new_v4(),
                tenant_id: auth_tenant,
                permissions: vec![Permission::MODULES_READ],
                client_id: None,
                scopes: Vec::new(),
                grant_type: "direct".into(),
            }));
            parts
                .extensions
                .insert(TenantContextExtension(TenantContext {
                    id: tenant_id,
                    name: "Tenant".into(),
                    slug: "tenant".into(),
                    domain: None,
                    settings: serde_json::json!({}),
                    default_locale: "en".into(),
                    is_active: active,
                }));
            let owner = Owner::new();
            let future = owner.with(|| {
                provide_context(parts);
                ScopedFuture::new(async {
                    let Err(error) = modules_server_context().await else {
                        panic!("no runtime is composed");
                    };
                    error.to_string()
                })
            });
            let error = future.await;
            assert!(error.contains(expected), "{error}");
        }
    }

    #[tokio::test]
    async fn native_build_reads_require_host_authority_even_with_tenant_manage() {
        let tenant_id = uuid::Uuid::new_v4();
        for authority in [
            None,
            HostAuthorityContext::read(uuid::Uuid::new_v4()),
            HostAuthorityContext::manage(uuid::Uuid::new_v4()),
        ] {
            let (mut parts, _) = axum::http::Request::new(()).into_parts();
            parts.extensions.insert(AuthContextExtension(AuthContext {
                user_id: uuid::Uuid::new_v4(),
                session_id: uuid::Uuid::new_v4(),
                tenant_id,
                permissions: vec![Permission::MODULES_MANAGE],
                client_id: None,
                scopes: Vec::new(),
                grant_type: "direct".into(),
            }));
            parts
                .extensions
                .insert(TenantContextExtension(TenantContext {
                    id: tenant_id,
                    name: "Tenant".into(),
                    slug: "tenant".into(),
                    domain: None,
                    settings: serde_json::json!({}),
                    default_locale: "en".into(),
                    is_active: true,
                }));
            if let Some(authority) = authority {
                parts.extensions.insert(authority);
            }
            let owner = Owner::new();
            let future = owner.with(|| {
                provide_context(parts);
                ScopedFuture::new(async {
                    let active = active_build_native().await.unwrap_err().to_string();
                    let history = build_history_native(10, 0).await.unwrap_err().to_string();
                    (active, history)
                })
            });
            let (active, history) = future.await;
            // A host operator passes admission and reaches the (uncomposed)
            // control lookup; tenant-only authority must be denied earlier.
            let expected = if authority.is_some() {
                "Platform build control is unavailable"
            } else {
                HOST_AUTHORITY_REQUIRED
            };
            assert!(active.contains(expected), "{active}");
            assert!(history.contains(expected), "{history}");
        }
    }
}
