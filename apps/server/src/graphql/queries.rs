use async_graphql::{Context, ErrorExtensions, FieldError, Object, Result};
use axum::http::StatusCode;
use chrono::{Duration, Utc};
use rustok_api::Permission;
use rustok_core::ModuleRegistry;
use rustok_telemetry::metrics;
use sea_orm::{
    ColumnTrait, Condition, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder,
    sea_query::{Expr, LikeExpr},
};
use std::fmt::Display;
use std::time::Instant;
use uuid::Uuid;

use crate::common::RequestContext;
use crate::context::{AuthContext, TenantContext};
use crate::error::Error as ServerError;
use crate::graphql::artifact_lifecycle::map_artifact_tenant_lifecycle_error;
use crate::graphql::types::{
    ActivityItem, ActivityUser, ArtifactDataPurgePreview, ArtifactSettingsPurgePreview,
    ArtifactTenantLifecycle, ArtifactUiActionAudit, ArtifactUiContribution, BuildJob,
    DashboardStats, InstalledModulePage, MarketplaceModule, MarketplaceRegistryFreshness,
    ModuleCompositionSnapshot, ModuleDependencyAction, ModuleDependencyPreview, ModuleDeployment,
    ModuleEffectivePolicyGql, ModuleNavigationPage, ModuleOperationRecoveryPlan,
    ModuleRegistryPage, Tenant, TenantModule, TenantModulePage, User, UserConnection, UserEdge,
    UserInvite, UsersFilter,
};
use crate::models::_entities::users::Column as UsersColumn;
use crate::models::users;
use crate::services::artifact_ui::{
    list_authorized_artifact_ui_action_audit, list_authorized_artifact_ui_contributions,
};
use crate::services::dashboard_user_activity;
use crate::services::effective_module_policy::EffectiveModulePolicyService;
use crate::services::module_lifecycle::{ModuleLifecycleService, ModuleOperationRecoveryError};
use crate::services::platform_composition::PlatformCompositionService;
use crate::services::rbac_service::RbacService;
use crate::services::read_snapshot::begin_read_snapshot;
use crate::services::server_runtime_context::ServerRuntimeContext;
use crate::services::user_directory;
use rustok_api::graphql::GraphQLError;
use rustok_api::graphql::{PageInfo, PaginationInput, encode_cursor};
use rustok_api::module_registry_contract::{
    MODULE_INVENTORY_PAGE_LIMIT, MODULE_INVENTORY_SCAN_LIMIT, ModuleInventoryPageError,
    ModuleInventoryPageRequest, module_inventory_page,
};
use rustok_build::SharedBuildControl;
use rustok_modules::{
    ModuleControlPlane, SharedStaticModuleRegistryReader, StaticModuleRegistryQuery,
};

pub(crate) async fn ensure_platform_build_read_permission(ctx: &Context<'_>) -> Result<()> {
    let authority = ctx
        .data_opt::<rustok_api::HostAuthorityContext>()
        .copied()
        .or_else(crate::host_authority::current_host_authority);
    if crate::services::platform_build_access::is_platform_build_operator(authority) {
        return Ok(());
    }

    Err(<FieldError as GraphQLError>::permission_denied(
        "Host-global read authority is required for platform build history and streams",
    ))
}

async fn require_reporting_permission(
    ctx: &Context<'_>,
    permission: Permission,
    permission_name: &'static str,
) -> Result<()> {
    let auth = ctx
        .data::<AuthContext>()
        .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
    let tenant = ctx.data::<TenantContext>()?;
    let db = ctx.data::<DatabaseConnection>()?;
    let allowed = RbacService::has_permission(db, &tenant.id, &auth.user_id, &permission)
        .await
        .map_err(|err| graphql_internal_error("GraphQL reporting authorization failed", err))?;
    if !allowed {
        return Err(<FieldError as GraphQLError>::permission_denied(
            permission_name,
        ));
    }
    Ok(())
}

/// Admit only requested, natively selected dashboard owners using the same
/// live serving policy as module GraphQL contributions. An absent/disabled
/// owner contributes the legacy zero values without touching its storage.
async fn dashboard_owner_admission(
    ctx: &Context<'_>,
    wants_blog: bool,
    wants_order: bool,
) -> Result<(bool, bool)> {
    use rustok_api::graphql::GraphqlRuntimeInputs;
    use rustok_api::module_policy::SharedModuleEffectivePolicyReader;

    if !wants_blog && !wants_order {
        return Ok((false, false));
    }
    let unavailable = || {
        <FieldError as GraphQLError>::internal_error("dashboard module authority is unavailable")
    };
    let inputs = ctx
        .data_opt::<GraphqlRuntimeInputs>()
        .ok_or_else(unavailable)?;
    let registry = inputs
        .shared_get::<ModuleRegistry>()
        .ok_or_else(unavailable)?;
    let blog = wants_blog && registry.contains("blog");
    let order = wants_order && registry.contains("order");
    if !blog && !order {
        return Ok((false, false));
    }
    let reader = inputs
        .shared_get::<SharedModuleEffectivePolicyReader>()
        .ok_or_else(unavailable)?;
    let tenant_id = ctx.data::<TenantContext>()?.id;
    let policy = reader
        .0
        .resolve(tenant_id)
        .await
        .map_err(|_| unavailable())?;
    let enabled = |slug: &str| {
        policy
            .decisions
            .iter()
            .any(|decision| decision.module_slug == slug && decision.enabled)
    };
    Ok((blog && enabled("blog"), order && enabled("order")))
}

fn graphql_internal_error(message: &'static str, _error: impl Display) -> FieldError {
    tracing::error!(
        error_code = "graphql_root_query_failed",
        operation = message,
        "GraphQL root query failed"
    );
    <FieldError as GraphQLError>::internal_error(message)
}

fn build_control_from_context(ctx: &Context<'_>) -> Result<SharedBuildControl> {
    ctx.data::<ServerRuntimeContext>()?
        .shared_get::<SharedBuildControl>()
        .ok_or_else(|| {
            <FieldError as GraphQLError>::internal_error("build control is not configured")
        })
}

fn user_directory_search_condition(search: &str) -> Condition {
    use sea_orm::ExprTrait;

    let pattern = rustok_auth::validation::literal_user_search_pattern(search);
    Condition::any()
        .add(Expr::col(UsersColumn::Email).like(LikeExpr::new(pattern.clone()).escape('|')))
        .add(Expr::col(UsersColumn::Name).like(LikeExpr::new(pattern).escape('|')))
}

fn calculate_percent_change(current: i64, previous: i64) -> f64 {
    if previous == 0 {
        if current == 0 { 0.0 } else { 100.0 }
    } else {
        ((current - previous) as f64 / previous as f64) * 100.0
    }
}

fn clamp_collection_limit(limit: Option<i32>) -> usize {
    limit.unwrap_or(100).clamp(1, 100) as usize
}

fn requested_collection_limit(limit: Option<i32>) -> Option<u64> {
    limit.map(|value| value.max(0) as u64)
}

fn marketplace_module_from_view(entry: rustok_api::MarketplaceModule) -> MarketplaceModule {
    entry.into()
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
            FieldError::new(format!("Module operation is not retryable: {reason}"))
                .extend_with(|_, ext| {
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
            tracing::error!(%err, "module post-hook retry failed in GraphQL recovery");
            FieldError::new("Module hook failed")
                .extend_with(|_, ext| {
                    ext.set("code", "MODULE_HOOK_FAILED");
                    ext.set("retryable_issue", true);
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
            graphql_internal_error("GraphQL query failed", err)
        }
        ModuleOperationRecoveryError::Policy(err) => {
            graphql_internal_error("GraphQL query failed", err)
        }
        ModuleOperationRecoveryError::Toggle(err) => {
            graphql_internal_error("GraphQL query failed", err)
        }
    }
}

pub(crate) async fn ensure_modules_read_permission(ctx: &Context<'_>) -> Result<()> {
    super::module_security::require_module_authority(
        ctx,
        super::module_security::ModuleAuthority::Read,
    )
    .await
}

fn inventory_request(
    limit: Option<i32>,
    offset: Option<i32>,
    snapshot: Option<String>,
) -> Result<ModuleInventoryPageRequest> {
    let bad_request =
        || <FieldError as GraphQLError>::bad_user_input("Invalid module inventory page");
    let offset = u32::try_from(offset.unwrap_or_default()).map_err(|_| bad_request())?;
    let limit = limit
        .map(u32::try_from)
        .transpose()
        .map_err(|_| bad_request())?
        .unwrap_or(MODULE_INVENTORY_PAGE_LIMIT);
    let request = ModuleInventoryPageRequest {
        offset,
        limit,
        snapshot,
    };
    request.validate().map_err(inventory_page_error)?;
    Ok(request)
}

fn inventory_page_error(error: ModuleInventoryPageError) -> FieldError {
    let message = error.to_string();
    match error {
        ModuleInventoryPageError::InvalidPage => {
            <FieldError as GraphQLError>::bad_user_input(&message)
        }
        ModuleInventoryPageError::Changed => <FieldError as GraphQLError>::conflict(&message),
        ModuleInventoryPageError::Unavailable => {
            <FieldError as GraphQLError>::internal_error(&message)
        }
    }
}

fn module_navigation_page(
    tenant_id: Uuid,
    enabled: Vec<String>,
    offset: i64,
    limit: i64,
    expected_snapshot: Option<&str>,
) -> Result<ModuleNavigationPage> {
    use sha2::{Digest, Sha256};

    // Hash the actual owner projection, not its policy revision: runtime
    // eligibility can change while the underlying tenant policy does not.
    let mut digest = Sha256::new();
    digest.update(b"rustok-module-navigation-v1");
    digest.update(tenant_id.as_bytes());
    for slug in &enabled {
        digest.update((slug.len() as u64).to_be_bytes());
        digest.update(slug.as_bytes());
    }
    let snapshot = format!("sha256:{}", hex::encode(digest.finalize()));
    if expected_snapshot.is_some_and(|expected| expected != snapshot.as_str()) {
        return Err(<FieldError as GraphQLError>::conflict(
            "Module availability changed; reload module navigation",
        ));
    }
    if offset != 0 && expected_snapshot.is_none() {
        return Err(<FieldError as GraphQLError>::bad_user_input(
            "A module navigation snapshot is required to continue pagination",
        ));
    }
    let total = enabled.len() as i64;
    let page_info = PageInfo::new(total, offset, limit);
    let enabled_slugs = enabled
        .into_iter()
        .skip(offset as usize)
        .take(limit as usize)
        .collect();
    Ok(ModuleNavigationPage {
        enabled_slugs,
        snapshot,
        page_info,
    })
}

async fn effective_module_policy_view(
    ctx: &Context<'_>,
) -> Result<rustok_api::ModuleEffectivePolicyView> {
    let db = ctx.data::<DatabaseConnection>()?;
    let tenant_id = ctx.data::<TenantContext>()?.id;
    let registry = ctx.data::<ModuleRegistry>()?;

    let result = if let Ok(runtime_ctx) =
        ctx.data::<crate::services::server_runtime_context::ServerRuntimeContext>()
    {
        let cache = runtime_ctx.effective_policy_cache();
        EffectiveModulePolicyService::resolve_cached(db, registry, tenant_id, &cache)
            .await
            .map(Into::into)
    } else {
        EffectiveModulePolicyService::resolve_view(db, registry, tenant_id).await
    };

    result.map_err(|_error| {
        tracing::error!(
            tenant_id = %tenant_id,
            error_code = "effective_module_policy_graphql_read_failed",
            "Effective module policy GraphQL read failed"
        );
        <FieldError as GraphQLError>::internal_error("effective module policy is unavailable")
    })
}

fn map_artifact_ui_contribution_error(error: ServerError) -> FieldError {
    match error {
        ServerError::NotFound => {
            <FieldError as GraphQLError>::not_found("Artifact installation is unavailable")
        }
        ServerError::Http(error) if error.status == StatusCode::FORBIDDEN => {
            <FieldError as GraphQLError>::permission_denied(
                "Permission denied for artifact UI contributions",
            )
        }
        _error => {
            tracing::error!(
                error_code = "artifact_ui_contribution_graphql_read_failed",
                "Artifact UI contribution GraphQL read failed"
            );
            <FieldError as GraphQLError>::internal_error(
                "Artifact UI contributions are unavailable",
            )
        }
    }
}

fn map_artifact_ui_action_audit_error(error: ServerError) -> FieldError {
    match error {
        ServerError::NotFound => {
            <FieldError as GraphQLError>::not_found("Artifact UI action is unavailable")
        }
        ServerError::Http(error) if error.status == StatusCode::FORBIDDEN => {
            <FieldError as GraphQLError>::permission_denied(
                "Permission denied for artifact UI action",
            )
        }
        _error => {
            tracing::error!(
                error_code = "artifact_ui_action_audit_graphql_read_failed",
                "Artifact UI action audit GraphQL read failed"
            );
            <FieldError as GraphQLError>::internal_error("Artifact UI action audit is unavailable")
        }
    }
}

async fn ensure_modules_manage_permission(ctx: &Context<'_>) -> Result<()> {
    super::module_security::require_module_authority(
        ctx,
        super::module_security::ModuleAuthority::Manage,
    )
    .await
}

#[derive(Default)]
pub struct RootQuery;

#[Object]
impl RootQuery {
    async fn health(&self) -> &str {
        "GraphQL is working!"
    }

    async fn api_version(&self) -> &str {
        env!("CARGO_PKG_VERSION")
    }

    async fn current_tenant(&self, ctx: &Context<'_>) -> Result<Tenant> {
        let tenant = ctx.data::<TenantContext>()?;
        Ok(Tenant {
            id: tenant.id,
            name: tenant.name.clone(),
            slug: tenant.slug.clone(),
        })
    }

    async fn enabled_modules(&self, ctx: &Context<'_>, limit: Option<i32>) -> Result<Vec<String>> {
        let requested_limit = requested_collection_limit(limit);
        let limit = clamp_collection_limit(limit);
        let modules = effective_module_policy_view(ctx)
            .await?
            .enabled_module_slugs()
            .into_iter()
            .take(limit)
            .collect::<Vec<_>>();

        metrics::record_read_path_budget(
            "graphql",
            "root.enabled_modules",
            requested_limit,
            limit as u64,
            modules.len(),
        );

        Ok(modules)
    }

    /// Effective public storefront modules for the admitted tenant.
    /// Channel validates the frontend connection, never the module set.
    async fn storefront_enabled_modules(
        &self,
        ctx: &Context<'_>,
        limit: Option<i32>,
    ) -> Result<Vec<String>> {
        let tenant = ctx.data::<TenantContext>()?;
        let request = ctx.data::<RequestContext>()?;
        if !tenant.is_active
            || tenant.id.is_nil()
            || tenant.id != request.tenant_id
            || ctx
                .data_opt::<AuthContext>()
                .is_some_and(|auth| auth.tenant_id != tenant.id)
        {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "Storefront policy is unavailable",
            ));
        }

        let enabled = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            effective_module_policy_view(ctx),
        )
        .await
        .map_err(|_| {
            <FieldError as GraphQLError>::internal_error(
                "Storefront module policy verification timed out",
            )
        })??
        .enabled_module_slugs();
        let requested_limit = requested_collection_limit(limit);
        let limit = clamp_collection_limit(limit);
        use rustok_api::{PortActor, PortContext};
        use rustok_channel_ports::{
            ActiveChannelSelectionPort, CHANNEL_ACTIVE_SELECTION_CLAIM, admit_frontend_channel,
        };

        let host = crate::services::host_runtime::host_runtime_context_from_context(
            ctx.data::<ServerRuntimeContext>()?,
        )
        .map_err(|err| graphql_internal_error("Storefront module admission is unavailable", err))?;
        let port = host
            .shared_get::<Option<std::sync::Arc<dyn ActiveChannelSelectionPort>>>()
            .unwrap_or_else(|| host.shared_get::<std::sync::Arc<dyn ActiveChannelSelectionPort>>());
        let context = PortContext::new(
            tenant.id.to_string(),
            PortActor::service("rustok-server.storefront-enabled-modules"),
            request.locale.clone(),
            request.correlation_id.clone(),
        )
        .with_claim(CHANNEL_ACTIVE_SELECTION_CLAIM)
        .with_deadline(std::time::Duration::from_secs(2));
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            admit_frontend_channel(
                port.as_deref(),
                context,
                request,
                ctx.data_opt::<rustok_api::ChannelContext>(),
            ),
        )
        .await
        .map_err(|_| {
            <FieldError as GraphQLError>::internal_error(
                "Storefront connection verification timed out",
            )
        })?
        .map_err(|err| graphql_internal_error("Storefront connection verification failed", err))?;
        let modules: Vec<_> = enabled.into_iter().take(limit).collect();
        metrics::record_read_path_budget(
            "graphql",
            "root.storefront_enabled_modules",
            requested_limit,
            limit as u64,
            modules.len(),
        );
        Ok(modules)
    }

    /// Authenticated shell projection. Does not grant module-registry authority.
    async fn module_navigation(
        &self,
        ctx: &Context<'_>,
        pagination: PaginationInput,
        snapshot: Option<String>,
    ) -> Result<ModuleNavigationPage> {
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let tenant = ctx.data::<TenantContext>()?;
        if auth.user_id.is_nil() || tenant.id.is_nil() || auth.tenant_id != tenant.id {
            return Err(<FieldError as GraphQLError>::unauthenticated());
        }
        let requested_limit = pagination.requested_limit();
        let (offset, limit) = pagination.normalize()?;
        let enabled = effective_module_policy_view(ctx)
            .await?
            .enabled_module_slugs();
        let page = module_navigation_page(tenant.id, enabled, offset, limit, snapshot.as_deref())?;
        metrics::record_read_path_budget(
            "graphql",
            "root.module_navigation",
            Some(requested_limit),
            limit as u64,
            page.enabled_slugs.len(),
        );
        Ok(page)
    }

    async fn module_effective_policy(&self, ctx: &Context<'_>) -> Result<ModuleEffectivePolicyGql> {
        ensure_modules_read_permission(ctx).await?;
        effective_module_policy_view(ctx).await.map(Into::into)
    }

    async fn module_registry(
        &self,
        ctx: &Context<'_>,
        limit: Option<i32>,
        offset: Option<i32>,
        snapshot: Option<String>,
    ) -> Result<ModuleRegistryPage> {
        ensure_modules_read_permission(ctx).await?;
        let request = inventory_request(limit, offset, snapshot)?;
        let effective_limit = u64::from(request.limit);
        let tenant = ctx.data::<TenantContext>()?;
        let request_context = ctx.data::<RequestContext>()?;
        let reader = ctx.data::<SharedStaticModuleRegistryReader>()?;
        let rows = reader
            .0
            .list(StaticModuleRegistryQuery {
                tenant_id: tenant.id,
                preferred_locale: request_context.locale.clone(),
                fallback_locale: tenant.default_locale.clone(),
            })
            .await
            .map_err(|_| {
                <FieldError as GraphQLError>::internal_error(
                    "static module registry projection is unavailable",
                )
            })?;
        let page = module_inventory_page(tenant.id, "module_registry", request, rows, |row| {
            &row.module_slug
        })
        .map_err(inventory_page_error)?;
        metrics::record_read_path_budget(
            "graphql",
            "root.module_registry",
            requested_collection_limit(limit),
            effective_limit,
            page.rows.len(),
        );
        Ok(page.into())
    }

    async fn tenant_modules(
        &self,
        ctx: &Context<'_>,
        limit: Option<i32>,
        offset: Option<i32>,
        snapshot: Option<String>,
    ) -> Result<TenantModulePage> {
        ensure_modules_read_permission(ctx).await?;
        let request = inventory_request(limit, offset, snapshot)?;
        let effective_limit = u64::from(request.limit);
        let tenant = ctx.data::<TenantContext>()?;
        let db = ctx.data::<DatabaseConnection>()?;
        let registry = ctx.data::<ModuleRegistry>()?;
        let rows = EffectiveModulePolicyService::static_tenant_module_views(
            db,
            registry,
            tenant.id,
            MODULE_INVENTORY_SCAN_LIMIT,
        )
        .await
        .map_err(|err| graphql_internal_error("GraphQL query failed", err))?;
        let page = module_inventory_page(tenant.id, "tenant_modules", request, rows, |row| {
            &row.module_slug
        })
        .map_err(inventory_page_error)?;
        metrics::record_read_path_budget(
            "graphql",
            "root.tenant_modules",
            requested_collection_limit(limit),
            effective_limit,
            page.rows.len(),
        );
        Ok(page.into())
    }

    /// Read one static module's operator settings and CAS revision from the
    /// same owner snapshot, including inherited state before the first save.
    async fn tenant_module_settings(
        &self,
        ctx: &Context<'_>,
        module_slug: String,
    ) -> Result<TenantModule> {
        use rustok_api::{PortErrorKind, StaticModuleSettingsAdminReader};

        let auth = ctx
            .data_opt::<AuthContext>()
            .ok_or_else(FieldError::unauthenticated)?;
        let tenant = ctx.data::<TenantContext>()?;
        let db = ctx.data::<DatabaseConnection>()?;
        let registry = ctx.data::<ModuleRegistry>()?;
        crate::services::static_module_settings_admin::ServerStaticModuleSettingsAdminReader::new(
            db.clone(),
            registry.clone(),
        )
        .read(tenant, auth, &module_slug)
        .await
        .map(Into::into)
        .map_err(|error| match error.kind {
            PortErrorKind::Forbidden => FieldError::permission_denied(&error.message),
            PortErrorKind::NotFound => FieldError::not_found(&error.message),
            PortErrorKind::Validation => FieldError::bad_user_input(&error.message),
            _ => graphql_internal_error("Module settings are unavailable", error),
        })
    }

    /// Tenant-owned admitted installations only; platform composition and
    /// physically observed serving readiness are deliberately separate.
    async fn tenant_artifact_installations(
        &self,
        ctx: &Context<'_>,
    ) -> Result<Vec<crate::graphql::types::ArtifactInstallationInventory>> {
        let (auth, tenant) =
            crate::graphql::mutations::ensure_modules_manage_permission(ctx).await?;
        let authority =
            crate::graphql::artifact_lifecycle::serving_authorization(ctx, &auth, tenant.id)
                .await?;
        let context = crate::graphql::mutations::module_command_context(
            auth.user_id,
            Some(tenant.id),
            Uuid::new_v4(),
        );
        let items = crate::graphql::artifact_lifecycle::artifact_lifecycle_control_plane(ctx)?
            .authorized_artifact_serving(authority)
            .tenant_artifact_inventory(tenant.id, &context)
            .await
            .map_err(
                crate::graphql::artifact_lifecycle::map_artifact_installation_lifecycle_error,
            )?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    /// Returns only the owner-issued tenant intent facts required to submit a
    /// revision-CAS artifact enablement command. The artifact descriptor,
    /// admission evidence, and owner tables remain private.
    async fn artifact_tenant_lifecycle(
        &self,
        ctx: &Context<'_>,
        installation_id: Uuid,
    ) -> Result<ArtifactTenantLifecycle> {
        ensure_modules_read_permission(ctx).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let tenant = ctx.data::<TenantContext>()?;
        let lifecycle = ModuleControlPlane::new(db.clone())
            .installation()
            .artifact_tenant_lifecycle_snapshot(installation_id, tenant.id)
            .await
            .map_err(map_artifact_tenant_lifecycle_error)?;

        let revision = i64::try_from(lifecycle.revision).map_err(|_| {
            <FieldError as GraphQLError>::internal_error(
                "Artifact tenant lifecycle revision is outside the GraphQL range",
            )
        })?;
        let expected_revision = i64::try_from(lifecycle.expected_revision).map_err(|_| {
            <FieldError as GraphQLError>::internal_error(
                "Artifact tenant lifecycle revision is outside the GraphQL range",
            )
        })?;
        Ok(ArtifactTenantLifecycle {
            installation_id: lifecycle.installation_id,
            enabled: lifecycle.enabled,
            revision,
            expected_revision,
        })
    }

    /// Returns only host-safe, exact-locale contributions that the current
    /// principal may render for one active artifact installation. The request
    /// context owns locale resolution; callers cannot provide a fallback.
    async fn artifact_ui_contributions(
        &self,
        ctx: &Context<'_>,
        installation_id: Uuid,
    ) -> Result<Vec<ArtifactUiContribution>> {
        ensure_modules_read_permission(ctx).await?;
        let runtime_ctx = ctx.data::<ServerRuntimeContext>()?;
        let tenant = ctx.data::<TenantContext>()?;
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let request = ctx.data::<RequestContext>()?;

        list_authorized_artifact_ui_contributions(
            runtime_ctx,
            tenant.id,
            auth.user_id,
            installation_id,
            &request.locale,
        )
        .await
        .map_err(map_artifact_ui_contribution_error)
        .map(|views| {
            views
                .into_iter()
                .map(ArtifactUiContribution::from)
                .collect()
        })
    }

    /// Returns redacted execution evidence for the admitted Action or Form
    /// contribution. The caller cannot select a raw binding ID, and the same
    /// dynamic RBAC permission that authorizes execution guards this read.
    async fn artifact_ui_action_audit(
        &self,
        ctx: &Context<'_>,
        installation_id: Uuid,
        contribution_id: String,
    ) -> Result<Vec<ArtifactUiActionAudit>> {
        ensure_modules_read_permission(ctx).await?;
        let runtime_ctx = ctx.data::<ServerRuntimeContext>()?;
        let tenant = ctx.data::<TenantContext>()?;
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;

        list_authorized_artifact_ui_action_audit(
            runtime_ctx,
            tenant.id,
            auth.user_id,
            installation_id,
            &contribution_id,
        )
        .await
        .map_err(map_artifact_ui_action_audit_error)
        .map(|entries| {
            entries
                .into_iter()
                .map(ArtifactUiActionAudit::from)
                .collect()
        })
    }

    /// Previews a dynamic artifact settings purge. Purge is permitted only if
    /// the installation is uninstalled/retired and a protected recovery point exists.
    async fn preview_tenant_artifact_settings_purge(
        &self,
        ctx: &Context<'_>,
        installation_id: Uuid,
    ) -> Result<ArtifactSettingsPurgePreview> {
        ensure_modules_read_permission(ctx).await?;
        let tenant = ctx.data::<TenantContext>()?;
        let db = ctx.data::<DatabaseConnection>()?;
        let preview = ModuleControlPlane::new(db.clone())
            .artifact_settings_purge_preview()
            .preview(tenant.id, installation_id)
            .await
            .map_err(crate::graphql::mutations::map_artifact_settings_recovery_error)?;
        let recovery_ready = ctx
            .data::<crate::services::artifact_purge_recovery_host::ArtifactSettingsRecoveryRuntime>(
            )
            .is_ok();
        Ok(ArtifactSettingsPurgePreview {
            installation_id: preview.installation_id,
            data_owner_id: preview.data_owner_id,
            settings_instance_id: preview.settings_instance_id,
            settings_revision: i64::try_from(preview.settings_revision).map_err(|_| {
                <FieldError as GraphQLError>::internal_error(
                    "Artifact settings revision exceeds the GraphQL integer range",
                )
            })?,
            has_recovery_point: preview.has_recovery_point,
            recovery_point_id: preview.recovery_point_id,
            can_purge: preview.can_purge && recovery_ready,
            reason: if preview.can_purge && !recovery_ready {
                "Protected settings recovery is unavailable".to_string()
            } else {
                preview.reason
            },
        })
    }

    /// Previews lifecycle eligibility for an exact retired installation.
    /// Active tenant-visible installations with the same slug block this preview.
    /// Traffic, job, and write-drain fences are not established by this read.
    async fn preview_tenant_artifact_data_purge(
        &self,
        ctx: &Context<'_>,
        installation_id: Uuid,
    ) -> Result<ArtifactDataPurgePreview> {
        ensure_modules_read_permission(ctx).await?;
        let tenant = ctx.data::<TenantContext>()?;
        let db = ctx.data::<DatabaseConnection>()?;
        let preview = ModuleControlPlane::new(db.clone())
            .artifact_data_purge_preview()
            .preview(tenant.id, installation_id)
            .await
            .map_err(crate::graphql::mutations::map_artifact_data_purge_error)?;
        Ok(ArtifactDataPurgePreview {
            installation_id: preview.installation_id,
            namespace_revision: i64::try_from(preview.namespace_revision).map_err(|_| {
                <FieldError as GraphQLError>::internal_error(
                    "Artifact data namespace revision exceeds the GraphQL integer range",
                )
            })?,
            records_to_purge: i64::try_from(preview.records_to_purge).map_err(|_| {
                <FieldError as GraphQLError>::internal_error(
                    "Artifact data record count exceeds the GraphQL integer range",
                )
            })?,
            can_purge: preview.can_purge,
            reason: preview.reason,
        })
    }

    async fn installed_modules(
        &self,
        ctx: &Context<'_>,
        limit: Option<i32>,
        offset: Option<i32>,
        snapshot: Option<String>,
    ) -> Result<InstalledModulePage> {
        ensure_modules_read_permission(ctx).await?;
        let request = inventory_request(limit, offset, snapshot)?;
        let effective_limit = u64::from(request.limit);
        let tenant = ctx.data::<TenantContext>()?;
        let db = ctx.data::<DatabaseConnection>()?;
        let rows = PlatformCompositionService::installed_modules(db)
            .await
            .map_err(|err| graphql_internal_error("GraphQL query failed", err))?;
        let page = module_inventory_page(tenant.id, "installed_modules", request, rows, |row| {
            &row.slug
        })
        .map_err(inventory_page_error)?;
        metrics::record_read_path_budget(
            "graphql",
            "root.installed_modules",
            requested_collection_limit(limit),
            effective_limit,
            page.rows.len(),
        );
        Ok(page.into())
    }

    /// Returns the immutable composition revision needed by every static
    /// module-set mutation. The manifest itself stays behind the owner facade.
    async fn module_composition_snapshot(
        &self,
        ctx: &Context<'_>,
    ) -> Result<ModuleCompositionSnapshot> {
        ensure_modules_read_permission(ctx).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let snapshot = PlatformCompositionService::active_snapshot_view(db)
            .await
            .map_err(|error| graphql_internal_error("GraphQL query failed", error))?;
        Ok(ModuleCompositionSnapshot::from(snapshot))
    }

    /// Configured frontend entries and surfaces mounted by the responding node.
    /// The query neither bootstraps composition nor probes external deployments.
    async fn module_deployment(&self, ctx: &Context<'_>) -> Result<Option<ModuleDeployment>> {
        super::mutations::ensure_platform_composition_operator(ctx).await?;
        let view = PlatformCompositionService::deployment_view(
            ctx.data::<DatabaseConnection>()?,
            ctx.data_opt::<ServerRuntimeContext>(),
        )
        .await
        .map_err(|error| graphql_internal_error("Module deployment is unavailable", error))?;
        Ok(view.map(Into::into))
    }

    async fn module_dependency_preview(
        &self,
        ctx: &Context<'_>,
        slug: String,
        action: ModuleDependencyAction,
        version: Option<String>,
    ) -> Result<ModuleDependencyPreview> {
        use super::mutations::{
            ensure_platform_composition_operator, map_platform_composition_error,
        };
        use crate::services::platform_composition::{
            PlatformCompositionError, PlatformCompositionModuleChange,
        };

        ensure_platform_composition_operator(ctx).await?;
        let module_slug = slug.trim().to_owned();
        if module_slug.is_empty() || module_slug.len() > 48 {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Invalid module slug",
            ));
        }
        let change = match action {
            ModuleDependencyAction::Install => {
                let version = version
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        <FieldError as GraphQLError>::bad_user_input(
                            "Module version must not be empty",
                        )
                    })?
                    .to_owned();
                PlatformCompositionModuleChange::Install {
                    module_slug,
                    version,
                }
            }
            ModuleDependencyAction::Uninstall => {
                PlatformCompositionModuleChange::Uninstall { module_slug }
            }
        };
        let db = ctx.data::<DatabaseConnection>()?;
        let registry = ctx.data::<ModuleRegistry>()?;
        let preview = PlatformCompositionService::dependency_preview(db, registry, &change)
            .await
            .map_err(map_platform_composition_error)?;
        Ok(ModuleDependencyPreview {
            revision: preview.revision,
            missing_dependencies: preview.impact.missing_dependencies,
            blocking_dependents: preview.impact.blocking_dependents,
            retained_dependencies: preview.impact.retained_dependencies,
            blocked_reason: preview.blocked_error.map(|error| {
                map_platform_composition_error(PlatformCompositionError::from(error)).message
            }),
        })
    }

    async fn marketplace(
        &self,
        ctx: &Context<'_>,
        search: Option<String>,
        category: Option<String>,
        tag: Option<String>,
        source: Option<String>,
        trust_level: Option<String>,
        only_compatible: Option<bool>,
        installed_only: Option<bool>,
        limit: Option<i32>,
    ) -> Result<Vec<MarketplaceModule>> {
        ensure_modules_read_permission(ctx).await?;

        let tenant = ctx.data::<TenantContext>()?;
        let request_context = ctx.data::<RequestContext>()?;
        let requested_limit = requested_collection_limit(limit);
        let limit = clamp_collection_limit(limit);
        let modules = ctx
            .data::<rustok_modules::SharedModuleMarketplaceCatalog>()?
            .0
            .list(rustok_modules::ModuleMarketplaceQuery {
                search,
                category,
                tag,
                source,
                trust_level,
                only_compatible: only_compatible.unwrap_or(true),
                installed_only: installed_only.unwrap_or(false),
                preferred_locale: Some(request_context.locale.clone()),
                fallback_locale: Some(tenant.default_locale.clone()),
                limit: limit as u32,
            })
            .await
            .map_err(|err| graphql_internal_error("GraphQL query failed", err))?
            .into_iter()
            .map(marketplace_module_from_view)
            .collect::<Vec<_>>();

        metrics::record_read_path_budget(
            "graphql",
            "root.marketplace",
            requested_limit,
            limit as u64,
            modules.len(),
        );

        Ok(modules)
    }

    async fn marketplace_module(
        &self,
        ctx: &Context<'_>,
        slug: String,
    ) -> Result<Option<MarketplaceModule>> {
        ensure_modules_read_permission(ctx).await?;

        let trimmed_slug = slug.trim();
        if trimmed_slug.is_empty() {
            return Ok(None);
        }
        let tenant = ctx.data::<TenantContext>()?;
        let request_context = ctx.data::<RequestContext>()?;
        let auth = ctx.data::<rustok_api::AuthContext>()?;
        let viewer = rustok_modules::ModuleMarketplaceViewer::from_authenticated_facts(
            auth.tenant_id,
            auth.user_id,
            auth.session_id,
            &auth.grant_type,
            auth.client_id,
            &auth.permissions,
        );
        ctx.data::<rustok_modules::SharedModuleMarketplaceCatalog>()?
            .0
            .get(
                trimmed_slug,
                viewer,
                Some(request_context.locale.clone()),
                Some(tenant.default_locale.clone()),
            )
            .await
            .map_err(|err| graphql_internal_error("GraphQL query failed", err))
            .map(|entry| entry.map(marketplace_module_from_view))
    }

    async fn marketplace_registry_freshness(
        &self,
        ctx: &Context<'_>,
    ) -> Result<Vec<MarketplaceRegistryFreshness>> {
        ensure_modules_manage_permission(ctx).await?;
        Ok(ctx
            .data::<rustok_modules::SharedModuleMarketplaceCatalog>()?
            .0
            .registry_freshness()
            .into_iter()
            .map(MarketplaceRegistryFreshness::from)
            .collect())
    }

    async fn module_operation_recovery_plan(
        &self,
        ctx: &Context<'_>,
        operation_id: Uuid,
    ) -> Result<Option<ModuleOperationRecoveryPlan>> {
        ensure_modules_read_permission(ctx).await?;
        if operation_id.is_nil() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Module operation recovery plan operation id must not be nil",
            ));
        }

        let db = ctx.data::<DatabaseConnection>()?;
        let tenant = ctx.data::<TenantContext>()?;
        let plan = match ModuleLifecycleService::module_operation_recovery_plan(
            db,
            tenant.id,
            operation_id,
        )
        .await
        {
            Ok(plan) => plan,
            Err(ModuleOperationRecoveryError::OperationNotFound) => return Ok(None),
            Err(err) => return Err(map_module_operation_recovery_error(err)),
        };

        let plan = ModuleOperationRecoveryPlan::try_from(
            rustok_api::ModuleOperationRecoveryPlanView::from(plan),
        )?;
        Ok(Some(plan))
    }

    async fn failed_module_operation_recovery_plans(
        &self,
        ctx: &Context<'_>,
        module_slug: Option<String>,
        limit: Option<i32>,
    ) -> Result<Vec<ModuleOperationRecoveryPlan>> {
        ensure_modules_read_permission(ctx).await?;

        let db = ctx.data::<DatabaseConnection>()?;
        let tenant = ctx.data::<TenantContext>()?;
        let requested_limit = requested_collection_limit(limit);
        let limit = clamp_collection_limit(limit);
        let module_slug = module_slug
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let plans = ModuleLifecycleService::failed_module_operation_recovery_plans(
            db,
            tenant.id,
            module_slug.as_deref(),
            limit,
        )
        .await
        .map_err(map_module_operation_recovery_error)?
        .into_iter()
        .map(|plan| {
            ModuleOperationRecoveryPlan::try_from(
                rustok_api::ModuleOperationRecoveryPlanView::from(plan),
            )
        })
        .collect::<Result<Vec<_>>>()?;

        metrics::record_read_path_budget(
            "graphql",
            "root.failed_module_operation_recovery_plans",
            requested_limit,
            limit as u64,
            plans.len(),
        );

        Ok(plans)
    }

    async fn active_build(&self, ctx: &Context<'_>) -> Result<Option<BuildJob>> {
        ensure_platform_build_read_permission(ctx).await?;

        let build = build_control_from_context(ctx)?
            .0
            .active_build()
            .await
            .map_err(|err| graphql_internal_error("GraphQL query failed", err))?;

        Ok(build.as_ref().map(BuildJob::from_snapshot))
    }

    async fn build_history(
        &self,
        ctx: &Context<'_>,
        #[graphql(default = 20)] limit: i32,
        #[graphql(default = 0)] offset: i32,
    ) -> Result<Vec<BuildJob>> {
        ensure_platform_build_read_permission(ctx).await?;

        let requested_limit = limit.max(0) as u64;
        let limit = limit.clamp(1, 100) as u64;
        let offset = offset.max(0) as u64;

        let builds = build_control_from_context(ctx)?
            .0
            .list_builds_page(limit, offset)
            .await
            .map_err(|err| graphql_internal_error("GraphQL query failed", err))?;

        let builds = builds
            .iter()
            .map(BuildJob::from_snapshot)
            .collect::<Vec<_>>();

        metrics::record_read_path_budget(
            "graphql",
            "root.build_history",
            Some(requested_limit),
            limit,
            builds.len(),
        );

        Ok(builds)
    }

    async fn me(&self, ctx: &Context<'_>) -> Result<Option<User>> {
        let auth = match ctx.data_opt::<AuthContext>() {
            Some(auth) => auth,
            None => return Ok(None),
        };
        let db = ctx.data::<DatabaseConnection>()?;
        let tenant = ctx.data::<TenantContext>()?;

        let user = users::Entity::find()
            .filter(UsersColumn::Id.eq(auth.user_id))
            .filter(UsersColumn::TenantId.eq(tenant.id))
            .one(db)
            .await
            .map_err(|err| graphql_internal_error("Unable to load current user", err))?;

        Ok(user.as_ref().map(User::from))
    }

    /// Advisory role destinations for creation, or for replacement when a target user ID is supplied.
    /// Requires users:manage. Default Customer creation does not require this query.
    async fn user_role_choices(
        &self,
        ctx: &Context<'_>,
        target_user_id: Option<uuid::Uuid>,
    ) -> Result<Vec<super::types::UserRoleChoice>> {
        use super::mutations::{
            effective_request_locale, map_user_mutation_error, user_mutation_context,
            user_mutation_runtime,
        };

        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let tenant = ctx.data::<TenantContext>()?;
        let context =
            user_mutation_context(ctx, auth, tenant, effective_request_locale(ctx, tenant))?;
        user_mutation_runtime(ctx)?
            .port()
            .list_user_role_choices(&context, target_user_id)
            .await
            .map(|roles| roles.into_iter().map(Into::into).collect())
            .map_err(map_user_mutation_error)
    }

    /// Advisory non-default roles eligible for invitation issuance. Requires users:manage.
    async fn invite_role_choices(
        &self,
        ctx: &Context<'_>,
    ) -> Result<Vec<super::types::UserRoleChoice>> {
        use super::mutations::{
            effective_request_locale, map_user_mutation_error, user_mutation_context,
            user_mutation_runtime,
        };
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let tenant = ctx.data::<TenantContext>()?;
        let context =
            user_mutation_context(ctx, auth, tenant, effective_request_locale(ctx, tenant))?;
        user_mutation_runtime(ctx)?
            .port()
            .list_invite_role_choices(&context)
            .await
            .map(|roles| roles.into_iter().map(Into::into).collect())
            .map_err(map_user_mutation_error)
    }

    async fn user(&self, ctx: &Context<'_>, id: uuid::Uuid) -> Result<Option<User>> {
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let tenant = ctx.data::<TenantContext>()?;
        let db = ctx.data::<DatabaseConnection>()?;

        let can_read_users = RbacService::has_permission(
            db,
            &tenant.id,
            &auth.user_id,
            &rustok_api::Permission::USERS_READ,
        )
        .await
        .map_err(|err| graphql_internal_error("GraphQL query failed", err))?;

        if !can_read_users {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "Permission denied: users:read required",
            ));
        }

        let user = users::Entity::find_by_id(id)
            .filter(UsersColumn::TenantId.eq(tenant.id))
            .one(db)
            .await
            .map_err(|err| graphql_internal_error("GraphQL query failed", err))?;

        Ok(user.as_ref().map(User::from))
    }

    async fn user_invites(
        &self,
        ctx: &Context<'_>,
        #[graphql(default = 50)] limit: i32,
    ) -> Result<Vec<UserInvite>> {
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let tenant = ctx.data::<TenantContext>()?;
        let locale = crate::graphql::mutations::effective_request_locale(ctx, tenant);
        crate::graphql::mutations::user_mutation_runtime(ctx)?
            .port()
            .list_user_invites(
                &crate::graphql::mutations::user_mutation_context(ctx, auth, tenant, locale)?,
                rustok_auth::UserInviteLedgerQuery {
                    limit: limit.clamp(1, 100) as u64,
                    status: None,
                    after: None,
                    search: None,
                    issued_from: None,
                    issued_through: None,
                },
            )
            .await
            .map(|page| page.items.into_iter().map(UserInvite::from).collect())
            .map_err(crate::graphql::mutations::map_user_mutation_error)
    }

    /// Filter by invitee email, status, and inclusive UTC issuance dates before pagination.
    /// Continue with the previous page's nextAfter and the same filters.
    async fn user_invite_ledger(
        &self,
        ctx: &Context<'_>,
        #[graphql(default = 20)] limit: i32,
        status: Option<super::types::GqlUserInviteStatus>,
        after: Option<uuid::Uuid>,
        search: Option<String>,
        issued_from: Option<chrono::NaiveDate>,
        issued_through: Option<chrono::NaiveDate>,
    ) -> Result<super::types::UserInviteLedgerPage> {
        use super::mutations::{
            effective_request_locale, map_user_mutation_error, user_mutation_context,
            user_mutation_runtime,
        };
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let tenant = ctx.data::<TenantContext>()?;
        let context =
            user_mutation_context(ctx, auth, tenant, effective_request_locale(ctx, tenant))?;
        user_mutation_runtime(ctx)?
            .port()
            .list_user_invites(
                &context,
                rustok_auth::UserInviteLedgerQuery {
                    limit: limit.clamp(1, 100) as u64,
                    status: status.map(Into::into),
                    after,
                    search,
                    issued_from,
                    issued_through,
                },
            )
            .await
            .map(Into::into)
            .map_err(map_user_mutation_error)
    }

    async fn users(
        &self,
        ctx: &Context<'_>,
        #[graphql(default)] pagination: PaginationInput,
        filter: Option<UsersFilter>,
        search: Option<String>,
    ) -> Result<UserConnection> {
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let tenant = ctx.data::<TenantContext>()?;
        let db = ctx.data::<DatabaseConnection>()?;

        let can_list_users = RbacService::has_permission(
            db,
            &tenant.id,
            &auth.user_id,
            &rustok_api::Permission::USERS_LIST,
        )
        .await
        .map_err(|err| graphql_internal_error("GraphQL query failed", err))?;

        if !can_list_users {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "Permission denied: users:list required",
            ));
        }

        let requested_limit = pagination.requested_limit();
        let (offset, limit) = pagination.normalize()?;
        let mut query = users::Entity::find()
            .filter(UsersColumn::TenantId.eq(tenant.id))
            // Stable cursor order needs a unique tie-breaker for equal timestamps.
            .order_by_asc(UsersColumn::CreatedAt)
            .order_by_asc(UsersColumn::Id);

        if let Some(filter) = filter {
            if let Some(role_slug) = rustok_auth::validation::normalize_user_role_filter(
                filter.role_slug.as_deref().unwrap_or_default(),
            )
            .map_err(|error| <FieldError as GraphQLError>::bad_user_input(&error.to_string()))?
            {
                query = query.filter(UsersColumn::Id.in_subquery(
                    rustok_rbac::tenant_role_user_ids_query(tenant.id, &role_slug),
                ));
            }

            if let Some(status) = filter.status {
                let status: rustok_core::UserStatus = status.into();
                query = query.filter(UsersColumn::Status.eq(status.to_string()));
            }
        }

        if let Some(search) = search {
            let search = search.trim();
            if !search.is_empty() {
                query = query.filter(user_directory_search_condition(search));
            }
        }
        let snapshot = user_directory::load_page(db, query, offset as u64, limit as u64)
            .await
            .map_err(|err| graphql_internal_error("GraphQL query failed", err))?;
        let total = i64::try_from(snapshot.total)
            .map_err(|err| graphql_internal_error("GraphQL user count is out of range", err))?;
        metrics::record_read_path_query(
            "graphql",
            "root.users",
            "count",
            snapshot.count_elapsed.as_secs_f64(),
            snapshot.total,
        );
        metrics::record_read_path_query(
            "graphql",
            "root.users",
            "users_page",
            snapshot.page_elapsed.as_secs_f64(),
            snapshot.rows.len() as u64,
        );

        let edges = snapshot
            .rows
            .iter()
            .enumerate()
            .map(|(index, user)| UserEdge {
                node: User::from(user),
                cursor: encode_cursor(offset + index as i64),
            })
            .collect::<Vec<_>>();

        metrics::record_read_path_budget(
            "graphql",
            "root.users",
            Some(requested_limit),
            limit as u64,
            edges.len(),
        );

        Ok(UserConnection {
            edges,
            page_info: PageInfo::new(total, offset, limit),
        })
    }

    async fn dashboard_stats(&self, ctx: &Context<'_>) -> Result<DashboardStats> {
        require_reporting_permission(ctx, Permission::ANALYTICS_READ, "analytics:read required")
            .await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let tenant = ctx.data::<TenantContext>()?;

        let now = Utc::now();
        let current_period_start = now - Duration::days(30);
        let previous_period_start = current_period_start - Duration::days(30);

        let selection = ctx.look_ahead();
        let wants_blog = cfg!(feature = "mod-blog")
            && (selection.field("totalPosts").exists() || selection.field("postsChange").exists());
        let wants_order = cfg!(feature = "mod-order")
            && [
                "totalOrders",
                "totalRevenue",
                "ordersChange",
                "revenueChange",
            ]
            .iter()
            .any(|name| selection.field(name).exists());
        let (_blog_enabled, _order_enabled) =
            dashboard_owner_admission(ctx, wants_blog, wants_order).await?;

        // The dashboard combines independently owned aggregates. Read them
        // through the same snapshot so one response cannot mix pre- and
        // post-commit values from different owner queries.
        let snapshot = begin_read_snapshot(db)
            .await
            .map_err(|err| graphql_internal_error("GraphQL query failed", err))?;

        // A user-only dashboard must not depend on a healthy Blog or Order
        // owner (or pay for its aggregate queries). The selected aggregates
        // still share this one database snapshot.
        let user_stats =
            if selection.field("totalUsers").exists() || selection.field("usersChange").exists() {
                let user_stats_started_at = Instant::now();
                let stats = dashboard_user_activity::load_user_stats_snapshot(
                    &snapshot,
                    tenant.id,
                    current_period_start,
                    previous_period_start,
                )
                .await
                .map_err(|err| graphql_internal_error("GraphQL query failed", err))?;
                metrics::record_read_path_query(
                    "graphql",
                    "root.dashboard_stats",
                    "users_snapshot",
                    user_stats_started_at.elapsed().as_secs_f64(),
                    stats.total_count.max(0) as u64,
                );
                stats
            } else {
                dashboard_user_activity::DashboardUserStatsSnapshot::default()
            };

        #[cfg(feature = "mod-blog")]
        let (total_posts, current_posts, previous_posts) = if _blog_enabled {
            let post_stats_started_at = Instant::now();
            let post_stats = rustok_blog::load_blog_post_stats_snapshot(
                &snapshot,
                rustok_api::StorageScope::from_active(tenant)
                    .map_err(|err| graphql_internal_error("GraphQL query failed", err))?,
                current_period_start,
                previous_period_start,
            )
            .await
            .map_err(|err| graphql_internal_error("GraphQL query failed", err))?;
            metrics::record_read_path_query(
                "graphql",
                "root.dashboard_stats",
                "posts_snapshot",
                post_stats_started_at.elapsed().as_secs_f64(),
                post_stats.total_count.max(0) as u64,
            );
            (
                post_stats.total_count,
                post_stats.current_count,
                post_stats.previous_count,
            )
        } else {
            (0, 0, 0)
        };
        #[cfg(not(feature = "mod-blog"))]
        let (total_posts, current_posts, previous_posts) = (0, 0, 0);

        #[cfg(feature = "mod-order")]
        let (
            total_orders,
            total_revenue,
            current_orders,
            previous_orders,
            current_revenue,
            previous_revenue,
        ) = if _order_enabled {
            let order_stats_started_at = Instant::now();
            let order_stats = rustok_order::load_order_stats_snapshot(
                &snapshot,
                tenant.id,
                current_period_start,
                previous_period_start,
            )
            .await
            .map_err(|err| graphql_internal_error("GraphQL query failed", err))?;
            metrics::record_read_path_query(
                "graphql",
                "root.dashboard_stats",
                "orders_snapshot",
                order_stats_started_at.elapsed().as_secs_f64(),
                order_stats.total_orders.max(0) as u64,
            );
            (
                order_stats.total_orders,
                order_stats.total_revenue,
                order_stats.current_orders,
                order_stats.previous_orders,
                order_stats.current_revenue,
                order_stats.previous_revenue,
            )
        } else {
            (0, 0, 0, 0, 0, 0)
        };
        #[cfg(not(feature = "mod-order"))]
        let (
            total_orders,
            total_revenue,
            current_orders,
            previous_orders,
            current_revenue,
            previous_revenue,
        ) = (0, 0, 0, 0, 0, 0);

        snapshot
            .commit()
            .await
            .map_err(|err| graphql_internal_error("GraphQL query failed", err))?;

        Ok(DashboardStats {
            total_users: user_stats.total_count,
            total_posts,
            total_orders,
            total_revenue,
            users_change: calculate_percent_change(
                user_stats.current_count,
                user_stats.previous_count,
            ),
            posts_change: calculate_percent_change(current_posts, previous_posts),
            orders_change: calculate_percent_change(current_orders, previous_orders),
            revenue_change: calculate_percent_change(current_revenue, previous_revenue),
        })
    }

    async fn recent_activity(
        &self,
        ctx: &Context<'_>,
        #[graphql(default)] limit: i64,
    ) -> Result<Vec<ActivityItem>> {
        require_reporting_permission(ctx, Permission::USERS_LIST, "users:list required").await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let tenant = ctx.data::<TenantContext>()?;

        let requested_limit = limit.max(0) as u64;
        let limit = limit.clamp(1, 50);

        let recent_users_started_at = Instant::now();
        let recent_users =
            dashboard_user_activity::load_recent_user_activity(db, tenant.id, limit as u64)
                .await
                .map_err(|err| graphql_internal_error("GraphQL query failed", err))?;
        metrics::record_read_path_query(
            "graphql",
            "root.recent_activity",
            "recent_users",
            recent_users_started_at.elapsed().as_secs_f64(),
            recent_users.len() as u64,
        );

        let activities = recent_users
            .into_iter()
            .map(|user| ActivityItem {
                id: user.id.to_string(),
                r#type: "user.created".to_string(),
                description: format!("New user {} joined", user.email),
                timestamp: user.created_at.to_rfc3339(),
                user: Some(ActivityUser {
                    id: user.id.to_string(),
                    name: user.name,
                }),
            })
            .collect::<Vec<_>>();

        metrics::record_read_path_budget(
            "graphql",
            "root.recent_activity",
            Some(requested_limit),
            limit as u64,
            activities.len(),
        );

        Ok(activities)
    }

    /// Query the current status of a governed module release transition.
    async fn module_transition_checkpoint(
        &self,
        ctx: &Context<'_>,
        operation_id: Uuid,
    ) -> Result<Option<crate::graphql::transition_lifecycle::ModuleTransitionCheckpointGql>> {
        ensure_modules_read_permission(ctx).await?;
        if operation_id.is_nil() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Module transition checkpoint operation id must not be nil",
            ));
        }
        let db = ctx.data::<DatabaseConnection>()?;
        let tenant = ctx.data::<TenantContext>()?;
        let checkpoint = ModuleControlPlane::new(db.clone())
            .transitions()
            .checkpoint(operation_id, Some(tenant.id))
            .await
            .map_err(crate::graphql::transition_lifecycle::map_transition_service_error)?;
        checkpoint
            .map(rustok_api::ModuleTransitionCheckpointView::from)
            .map(TryInto::try_into)
            .transpose()
    }

    /// Query all unresolved governed module release transitions, including
    /// transitions waiting for explicit operator intervention.
    async fn active_module_transitions(
        &self,
        ctx: &Context<'_>,
    ) -> Result<Vec<crate::graphql::transition_lifecycle::ModuleTransitionCheckpointGql>> {
        ensure_modules_read_permission(ctx).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let tenant = ctx.data::<TenantContext>()?;
        let checkpoints = ModuleControlPlane::new(db.clone())
            .transitions()
            .active_checkpoints(Some(tenant.id))
            .await
            .map_err(crate::graphql::transition_lifecycle::map_transition_service_error)?;
        checkpoints
            .into_iter()
            .map(rustok_api::ModuleTransitionCheckpointView::from)
            .map(TryInto::try_into)
            .collect()
    }

    /// Query all active artifact retention holds protecting CAS blobs, slots, and recovery points.
    async fn module_retention_holds(
        &self,
        ctx: &Context<'_>,
    ) -> Result<Vec<crate::graphql::transition_lifecycle::RetentionHoldGql>> {
        ensure_modules_read_permission(ctx).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let tenant = ctx.data::<TenantContext>()?;
        let holds = ModuleControlPlane::new(db.clone())
            .transitions()
            .retention_holds(Some(tenant.id))
            .await
            .map_err(crate::graphql::transition_lifecycle::map_transition_service_error)?;
        holds
            .into_iter()
            .map(rustok_api::ModuleRetentionHoldView::from)
            .map(TryInto::try_into)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{graphql_internal_error, map_module_operation_recovery_error};
    use crate::services::module_lifecycle::ModuleOperationRecoveryError;

    #[tokio::test]
    async fn reporting_queries_without_auth_are_denied_before_reading_tenant_data() {
        let schema = async_graphql::Schema::build(
            super::RootQuery,
            async_graphql::EmptyMutation,
            async_graphql::EmptySubscription,
        )
        .finish();

        for field in ["dashboardStats { totalUsers }", "recentActivity { id }"] {
            let response = schema
                .execute(async_graphql::Request::new(format!("{{ {field} }}")))
                .await;
            assert!(!response.errors.is_empty(), "{field} must require auth");
            assert!(
                response.errors.iter().any(|error| {
                    error.message.contains("auth") || error.message.contains("Authentication")
                }),
                "expected authentication error for {field}: {:?}",
                response.errors
            );
        }
    }

    #[tokio::test]
    async fn dashboard_user_selection_does_not_read_unselected_owner_tables() {
        use crate::services::rbac_request_scope::{RbacRequestScope, with_rbac_request_scope};
        use rustok_api::{AuthContext, Permission, TenantContext};
        use sea_orm::{ConnectionTrait, Database, DbBackend, Statement};
        use uuid::Uuid;

        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE users (tenant_id BLOB NOT NULL, created_at TEXT NOT NULL)",
        )
        .await
        .unwrap();
        let tenant_id = Uuid::new_v4();
        let actor_id = Uuid::new_v4();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO users VALUES (?1, ?2)",
            [tenant_id.into(), chrono::Utc::now().fixed_offset().into()],
        ))
        .await
        .unwrap();
        let tenant = TenantContext {
            id: tenant_id,
            name: "Dashboard tenant".into(),
            slug: "dashboard-tenant".into(),
            domain: None,
            settings: serde_json::json!({}),
            default_locale: "en".into(),
            is_active: true,
        };
        let permissions = vec![Permission::ANALYTICS_READ];
        let auth = AuthContext {
            user_id: actor_id,
            session_id: Uuid::new_v4(),
            tenant_id,
            permissions: permissions.clone(),
            client_id: None,
            scopes: Vec::new(),
            grant_type: "direct".into(),
        };
        let scope = RbacRequestScope::new(
            tenant_id,
            actor_id,
            permissions,
            rustok_core::UserRole::Admin,
        );
        let schema = async_graphql::Schema::build(
            super::RootQuery,
            async_graphql::EmptyMutation,
            async_graphql::EmptySubscription,
        )
        .data(db.clone())
        .finish();

        // Aliases and fragment spreads must not bypass the selected aggregate.
        let result = with_rbac_request_scope(
            Some(scope.clone()),
            schema.execute(async_graphql::Request::new(
                "query { dashboardStats { ...Users } } fragment Users on DashboardStats { count: totalUsers usersChange }"
            ).data(tenant.clone()).data(auth.clone())),
        ).await;
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        let data = result.data.into_json().unwrap();
        assert_eq!(data["dashboardStats"]["count"], 1);
        assert_eq!(data["dashboardStats"]["usersChange"].as_f64(), Some(100.0));

        // Even with Blog/Order compiled, the full dashboard is valid for a
        // bare selected registry. A selected, disabled owner is not read,
        // while failed authority or admitted-but-missing storage is an error.
        use rustok_api::graphql::GraphqlRuntimeInputs;
        use rustok_api::module_policy::{
            ModuleEffectivePolicyDecisionView, ModuleEffectivePolicyReader,
            ModuleEffectivePolicyReaderError, ModuleEffectivePolicySelectionSource,
            ModuleEffectivePolicyView, SharedModuleEffectivePolicyReader,
        };
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        struct PolicyReader {
            enabled: Option<bool>,
            tenant_id: Uuid,
            calls: Arc<AtomicUsize>,
        }
        #[async_trait::async_trait]
        impl ModuleEffectivePolicyReader for PolicyReader {
            async fn resolve(
                &self,
                tenant_id: Uuid,
            ) -> std::result::Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError>
            {
                assert_eq!(tenant_id, self.tenant_id);
                self.calls.fetch_add(1, Ordering::SeqCst);
                let enabled = self
                    .enabled
                    .ok_or(ModuleEffectivePolicyReaderError::Unavailable)?;
                Ok(ModuleEffectivePolicyView {
                    policy_revision: "fixture".into(),
                    decisions: ["blog", "order"]
                        .into_iter()
                        .map(|slug| ModuleEffectivePolicyDecisionView {
                            module_slug: slug.into(),
                            enabled,
                            selection_source: ModuleEffectivePolicySelectionSource::ManifestDefault,
                            policy_revision: "fixture".into(),
                            denial_reasons: vec![],
                        })
                        .collect(),
                })
            }
        }

        let has_optional_owners = cfg!(any(feature = "mod-blog", feature = "mod-order"));
        for (selected, policy, storage) in [
            (false, None, false),
            (true, Some(false), false),
            (true, None, false),
            (true, Some(true), false),
            (true, Some(true), true),
            (true, Some(false), true),
        ] {
            // Create real aggregate inputs only after proving the absent-table
            // cases. The final disabled request must not expose retained rows.
            if storage && policy == Some(true) {
                db.execute_unprepared(
                    "CREATE TABLE blog_posts (tenant_id BLOB NOT NULL, created_at TEXT NOT NULL);
                     CREATE TABLE orders (tenant_id BLOB NOT NULL, created_at TEXT NOT NULL,
                         currency_code TEXT NOT NULL, total_amount NUMERIC NOT NULL);",
                )
                .await
                .unwrap();
                db.execute_raw(Statement::from_sql_and_values(
                    DbBackend::Sqlite,
                    "INSERT INTO blog_posts VALUES (?1, ?2)",
                    [tenant_id.into(), chrono::Utc::now().fixed_offset().into()],
                ))
                .await
                .unwrap();
                db.execute_raw(Statement::from_sql_and_values(
                    DbBackend::Sqlite,
                    "INSERT INTO orders VALUES (?1, ?2, 'USD', 12.34)",
                    [tenant_id.into(), chrono::Utc::now().fixed_offset().into()],
                ))
                .await
                .unwrap();
            }
            #[allow(unused_mut)]
            let mut registry = rustok_core::ModuleRegistry::new();
            if selected {
                #[cfg(feature = "mod-blog")]
                {
                    registry = registry.register(rustok_blog::BlogModule);
                }
                #[cfg(feature = "mod-order")]
                {
                    registry = registry.register(rustok_order::OrderModule);
                }
            }
            let calls = Arc::new(AtomicUsize::new(0));
            let host = rustok_api::HostRuntimeContext::new(db.clone())
                .with_shared_value(registry)
                .with_shared_value(SharedModuleEffectivePolicyReader(Arc::new(PolicyReader {
                    enabled: policy,
                    tenant_id,
                    calls: calls.clone(),
                })));
            let schema = async_graphql::Schema::build(
                super::RootQuery,
                async_graphql::EmptyMutation,
                async_graphql::EmptySubscription,
            )
            .data(db.clone())
            .data(GraphqlRuntimeInputs::new(host))
            .finish();
            let result = with_rbac_request_scope(
                Some(scope.clone()),
                schema.execute(async_graphql::Request::new(
                    "{ dashboardStats { totalUsers totalPosts totalOrders totalRevenue postsChange ordersChange revenueChange } }"
                ).data(tenant.clone()).data(auth.clone())),
            ).await;
            let expects_error = selected
                && has_optional_owners
                && (policy.is_none() || (policy == Some(true) && !storage));
            assert_eq!(
                !result.errors.is_empty(),
                expects_error,
                "{selected} {policy:?}: {:?}",
                result.errors
            );
            assert_eq!(
                calls.load(Ordering::SeqCst),
                if selected && has_optional_owners {
                    1
                } else {
                    0
                }
            );
            if !expects_error {
                let data = result.data.into_json().unwrap();
                let stats = &data["dashboardStats"];
                assert_eq!(stats["totalUsers"], 1);
                let enabled_blog =
                    selected && storage && policy == Some(true) && cfg!(feature = "mod-blog");
                let enabled_order =
                    selected && storage && policy == Some(true) && cfg!(feature = "mod-order");
                assert_eq!(stats["totalPosts"], i64::from(enabled_blog));
                assert_eq!(stats["totalOrders"], i64::from(enabled_order));
                assert_eq!(stats["totalRevenue"], if enabled_order { 1234 } else { 0 });
                assert_eq!(
                    stats["postsChange"].as_f64(),
                    Some(if enabled_blog { 100.0 } else { 0.0 })
                );
                for field in ["ordersChange", "revenueChange"] {
                    assert_eq!(
                        stats[field].as_f64(),
                        Some(if enabled_order { 100.0 } else { 0.0 }),
                        "{field}"
                    );
                }
            }
        }
    }

    #[test]
    fn user_search_treats_sql_wildcards_as_literal_text() {
        use sea_orm::{DbBackend, EntityTrait, QueryFilter, QueryOrder, QueryTrait};

        assert_eq!(
            rustok_auth::validation::literal_user_search_pattern("a%_b|c"),
            "%a|%|_b||c%"
        );
        let query = crate::models::users::Entity::find()
            .filter(super::user_directory_search_condition("test_%"))
            .order_by_asc(super::UsersColumn::CreatedAt)
            .order_by_asc(super::UsersColumn::Id);
        let sql = query.build(DbBackend::Sqlite).to_string();
        assert!(sql.contains("ESCAPE '|'"), "{sql}");
        assert!(sql.contains("|_"), "{sql}");
        assert!(sql.contains("|%"), "{sql}");
        let order = sql.split("ORDER BY").nth(1).expect("deterministic order");
        assert!(order.find("created_at").unwrap() < order.find("id").unwrap());
    }

    #[test]
    fn graphql_internal_error_redacts_backend_diagnostics() {
        let error = graphql_internal_error(
            "Unable to load current user",
            "database password=secret table=accounts query=SELECT * FROM accounts",
        );

        assert_eq!(error.message, "Unable to load current user");
        assert!(!error.message.contains("database password=secret"));
    }

    #[test]
    fn module_recovery_post_hook_error_redacts_backend_diagnostics() {
        let error =
            map_module_operation_recovery_error(ModuleOperationRecoveryError::PostHookFailed(
                "post-hook: database password=secret".to_string(),
            ));

        assert_eq!(error.message, "Module hook failed");
        assert!(!error.message.contains("database password=secret"));
    }
}

#[cfg(test)]
mod module_navigation_tests {
    use super::{Uuid, module_navigation_page};

    #[test]
    fn large_navigation_is_bounded_and_stays_on_one_tenant_snapshot() {
        let modules = (0..121)
            .map(|id| format!("test_{id:03}"))
            .collect::<Vec<_>>();
        let tenant = Uuid::from_u128(1);
        let first = module_navigation_page(tenant, modules.clone(), 0, 100, None).unwrap();
        assert_eq!(first.enabled_slugs, modules[..100]);
        assert!(first.page_info.has_next_page);
        let last = module_navigation_page(tenant, modules.clone(), 100, 100, Some(&first.snapshot))
            .unwrap();
        assert_eq!(last.enabled_slugs, modules[100..]);
        assert!(!last.page_info.has_next_page);
        assert!(module_navigation_page(tenant, modules.clone(), 100, 100, None).is_err());
        assert!(
            module_navigation_page(
                Uuid::from_u128(2),
                modules.clone(),
                100,
                100,
                Some(&first.snapshot)
            )
            .is_err()
        );

        let mut changed = modules;
        changed[0] = "changed".to_owned();
        assert!(module_navigation_page(tenant, changed, 100, 100, Some(&first.snapshot)).is_err());
    }
}
