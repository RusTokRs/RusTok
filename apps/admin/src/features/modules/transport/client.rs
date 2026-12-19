use rustok_api::module_registry_contract::{
    MODULE_INVENTORY_PAGE_LIMIT, MODULE_INVENTORY_SCAN_LIMIT, ModuleInventoryPage,
    ModuleInventoryPageRequest,
};
use rustok_ui_transport::UiTransportPath;

use crate::entities::module::{
    ArtifactRollback, BuildJob, InstalledModule, MarketplaceModule, ModuleCompositionSnapshot,
    ModuleInfo, ModuleOperationRecoveryPlan, TenantModule, ToggleModuleResult,
};
use crate::shared::api::{ApiError, map_server_fn_error, request};

use super::native_server_adapter::*;
use super::types::*;

fn selected_transport_path() -> UiTransportPath {
    if cfg!(all(target_arch = "wasm32", not(feature = "hydrate"))) {
        UiTransportPath::Graphql
    } else {
        UiTransportPath::NativeServer
    }
}

const MODULE_NAVIGATION_PAGE_LIMIT: usize = 100;

#[derive(Default)]
struct ModuleNavigationRead {
    scope: Option<(String, usize)>,
    slugs: Vec<String>,
    seen: std::collections::HashSet<String>,
}

impl ModuleNavigationRead {
    fn append(&mut self, page: ModuleNavigationPage) -> Result<bool, ApiError> {
        let ModuleNavigationPage {
            enabled_slugs,
            snapshot,
            page_info,
        } = page;
        let total = page_info.total_count;
        let valid_snapshot = snapshot.strip_prefix("sha256:").is_some_and(|digest| {
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        });
        let remaining = total.checked_sub(self.slugs.len());
        let next = remaining.is_some_and(|remaining| remaining > enabled_slugs.len());
        if !valid_snapshot
            || self
                .scope
                .as_ref()
                .is_some_and(|known| known.0 != snapshot || known.1 != total)
            || remaining.is_none_or(|remaining| {
                enabled_slugs.len() != remaining.min(MODULE_NAVIGATION_PAGE_LIMIT)
            })
            || next != page_info.has_next_page
        {
            return Err(ApiError::Graphql(
                "Invalid module navigation snapshot".to_owned(),
            ));
        }
        // Validate the entire batch before advancing the accumulated snapshot.
        let mut batch = std::collections::HashSet::new();
        for slug in &enabled_slugs {
            if !rustok_api::is_valid_module_slug(slug)
                || self.seen.contains(slug)
                || !batch.insert(slug.clone())
            {
                return Err(ApiError::Graphql(
                    "Invalid module navigation slug".to_owned(),
                ));
            }
        }
        self.seen.extend(batch);
        self.slugs.extend(enabled_slugs);
        self.scope.get_or_insert((snapshot, total));
        Ok(next)
    }
}

pub async fn fetch_module_navigation_slugs(
    token: Option<String>,
    tenant_slug: Option<String>,
    host_path: Option<UiTransportPath>,
) -> Result<Vec<String>, ApiError> {
    match host_path.unwrap_or_else(selected_transport_path) {
        UiTransportPath::NativeServer => module_navigation_slugs_native()
            .await
            .map_err(map_server_fn_error),
        UiTransportPath::Graphql => {
            let mut read = ModuleNavigationRead::default();
            loop {
                let response: ModuleNavigationSlugsResponse = request(
                    MODULE_NAVIGATION_SLUGS_QUERY,
                    serde_json::json!({
                        "pagination": { "offset": read.slugs.len(), "limit": MODULE_NAVIGATION_PAGE_LIMIT },
                        "snapshot": read.scope.as_ref().map(|(snapshot, _)| snapshot)
                    }),
                    token.clone(),
                    tenant_slug.clone(),
                )
                .await?;
                if !read.append(response.module_navigation)? {
                    return Ok(read.slugs);
                }
            }
        }
    }
}

async fn read_module_inventory<T, F, Fut>(load: F, slug: fn(&T) -> &str) -> Result<Vec<T>, ApiError>
where
    F: Fn(ModuleInventoryPageRequest) -> Fut,
    Fut: std::future::Future<Output = Result<ModuleInventoryPage<T>, ApiError>>,
{
    let invalid = || ApiError::Graphql("Module inventory is incomplete or changed".into());
    let mut snapshot = None;
    let mut total_count = None;
    let mut rows = Vec::new();
    let mut seen = std::collections::HashSet::new();
    loop {
        let offset = rows.len() as u32;
        let request = ModuleInventoryPageRequest {
            offset,
            limit: MODULE_INVENTORY_PAGE_LIMIT,
            snapshot: snapshot.clone(),
        };
        let page = load(request).await?;
        let next = ModuleInventoryPageRequest {
            offset: 0,
            limit: MODULE_INVENTORY_PAGE_LIMIT,
            snapshot: Some(page.snapshot.clone()),
        };
        let remaining = page.total_count.checked_sub(offset).ok_or_else(invalid)?;
        if next.validate().is_err()
            || page.total_count >= MODULE_INVENTORY_SCAN_LIMIT
            || page.rows.len() != remaining.min(MODULE_INVENTORY_PAGE_LIMIT) as usize
            || snapshot
                .as_ref()
                .is_some_and(|expected| expected != &page.snapshot)
            || total_count.is_some_and(|expected| expected != page.total_count)
        {
            return Err(invalid());
        }
        for row in &page.rows {
            let value = slug(row);
            if !rustok_api::is_valid_module_slug(value) || !seen.insert(value.to_owned()) {
                return Err(invalid());
            }
        }
        rows.extend(page.rows);
        if rows.len() == page.total_count as usize {
            return Ok(rows);
        }
        snapshot = Some(page.snapshot);
        total_count = Some(page.total_count);
    }
}

pub async fn fetch_modules(
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<Vec<ModuleInfo>, ApiError> {
    read_module_inventory(
        |page| {
            let token = token.clone();
            let tenant_slug = tenant_slug.clone();
            async move {
                match selected_transport_path() {
                    UiTransportPath::NativeServer => list_module_registry_native(page)
                        .await
                        .map_err(map_server_fn_error),
                    UiTransportPath::Graphql => {
                        let response: ModuleRegistryResponse =
                            request(MODULE_REGISTRY_QUERY, page, token, tenant_slug).await?;
                        Ok(response.module_registry)
                    }
                }
            }
        },
        |row| &row.module_slug,
    )
    .await
}

pub async fn fetch_installed_modules(
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<Vec<InstalledModule>, ApiError> {
    read_module_inventory(
        |page| {
            let token = token.clone();
            let tenant_slug = tenant_slug.clone();
            async move {
                match selected_transport_path() {
                    UiTransportPath::NativeServer => list_installed_modules_native(page)
                        .await
                        .map_err(map_server_fn_error),
                    UiTransportPath::Graphql => {
                        let response: InstalledModulesResponse =
                            request(INSTALLED_MODULES_QUERY, page, token, tenant_slug).await?;
                        Ok(response.installed_modules)
                    }
                }
            }
        },
        |row| &row.slug,
    )
    .await
}

/// Reads the immutable revision that every static module-set mutation must
/// present for optimistic concurrency. Static composition writes stay on the
/// public GraphQL path, including SSR hosts, so headless callers share the
/// exact same owner contract.
pub async fn fetch_module_composition_snapshot(
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<ModuleCompositionSnapshot, ApiError> {
    let response: ModuleCompositionSnapshotResponse = request(
        MODULE_COMPOSITION_SNAPSHOT_QUERY,
        serde_json::json!({}),
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.module_composition_snapshot)
}

pub async fn fetch_module_deployment(
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<Option<rustok_api::module_composition::ModuleDeploymentView>, ApiError> {
    let response: ModuleDeploymentResponse = request(
        MODULE_DEPLOYMENT_QUERY,
        serde_json::json!({}),
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.module_deployment)
}

pub async fn fetch_module_dependency_preview(
    slug: String,
    action: ModuleDependencyAction,
    version: Option<String>,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<ModuleDependencyPreview, ApiError> {
    let response: ModuleDependencyPreviewResponse = request(
        MODULE_DEPENDENCY_PREVIEW_QUERY,
        serde_json::json!({ "slug": slug, "action": action, "version": version }),
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.module_dependency_preview)
}

pub async fn fetch_tenant_modules(
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<Vec<TenantModule>, ApiError> {
    read_module_inventory(
        |page| {
            let token = token.clone();
            let tenant_slug = tenant_slug.clone();
            async move {
                match selected_transport_path() {
                    UiTransportPath::NativeServer => list_tenant_modules_native(page)
                        .await
                        .map_err(map_server_fn_error),
                    UiTransportPath::Graphql => {
                        let response: TenantModulesResponse =
                            request(TENANT_MODULES_QUERY, page, token, tenant_slug).await?;
                        Ok(response.tenant_modules)
                    }
                }
            }
        },
        |row| &row.module_slug,
    )
    .await
}

pub async fn fetch_marketplace_modules(
    token: Option<String>,
    tenant_slug: Option<String>,
    variables: MarketplaceVariables,
) -> Result<Vec<MarketplaceModule>, ApiError> {
    if token.is_some() {
        let response: MarketplaceResponse =
            request(MARKETPLACE_QUERY, variables, token, tenant_slug).await?;
        return Ok(response.marketplace);
    }

    match selected_transport_path() {
        UiTransportPath::NativeServer => list_marketplace_modules_native(
            variables.search,
            variables.category,
            variables.tag,
            variables.source,
            variables.trust_level,
            variables.only_compatible,
            variables.installed_only,
        )
        .await
        .map_err(map_server_fn_error),
        UiTransportPath::Graphql => {
            let response: MarketplaceResponse =
                request(MARKETPLACE_QUERY, variables, token, tenant_slug).await?;
            Ok(response.marketplace)
        }
    }
}

pub async fn fetch_marketplace_module(
    slug: String,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<Option<MarketplaceModule>, ApiError> {
    if token.is_some() {
        let response: MarketplaceModuleResponse = request(
            MARKETPLACE_MODULE_QUERY,
            MarketplaceModuleVariables { slug },
            token,
            tenant_slug,
        )
        .await?;
        return Ok(response.marketplace_module);
    }

    match selected_transport_path() {
        UiTransportPath::NativeServer => marketplace_module_native(slug)
            .await
            .map_err(map_server_fn_error),
        UiTransportPath::Graphql => {
            let response: MarketplaceModuleResponse = request(
                MARKETPLACE_MODULE_QUERY,
                MarketplaceModuleVariables { slug },
                token,
                tenant_slug,
            )
            .await?;
            Ok(response.marketplace_module)
        }
    }
}

pub async fn fetch_marketplace_registry_freshness(
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<Vec<rustok_api::MarketplaceRegistryFreshness>, ApiError> {
    if token.is_some() {
        let response: MarketplaceRegistryFreshnessResponse = request(
            MARKETPLACE_REGISTRY_FRESHNESS_QUERY,
            serde_json::json!({}),
            token,
            tenant_slug,
        )
        .await?;
        return Ok(response.marketplace_registry_freshness);
    }

    match selected_transport_path() {
        UiTransportPath::NativeServer => marketplace_registry_freshness_native()
            .await
            .map_err(map_server_fn_error),
        UiTransportPath::Graphql => {
            let response: MarketplaceRegistryFreshnessResponse = request(
                MARKETPLACE_REGISTRY_FRESHNESS_QUERY,
                serde_json::json!({}),
                token,
                tenant_slug,
            )
            .await?;
            Ok(response.marketplace_registry_freshness)
        }
    }
}

pub async fn fetch_active_build(
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<Option<BuildJob>, ApiError> {
    match selected_transport_path() {
        UiTransportPath::NativeServer => active_build_native().await.map_err(map_server_fn_error),
        UiTransportPath::Graphql => {
            let response: ActiveBuildResponse = request(
                ACTIVE_BUILD_QUERY,
                serde_json::json!({}),
                token,
                tenant_slug,
            )
            .await?;
            Ok(response.active_build)
        }
    }
}

pub async fn fetch_build_history(
    token: Option<String>,
    tenant_slug: Option<String>,
    limit: i32,
    offset: i32,
) -> Result<Vec<BuildJob>, ApiError> {
    match selected_transport_path() {
        UiTransportPath::NativeServer => build_history_native(limit, offset)
            .await
            .map_err(map_server_fn_error),
        UiTransportPath::Graphql => {
            let response: BuildHistoryResponse = request(
                BUILD_HISTORY_QUERY,
                BuildHistoryVariables { limit, offset },
                token,
                tenant_slug,
            )
            .await?;
            Ok(response.build_history)
        }
    }
}

pub async fn toggle_module(
    module_slug: String,
    enabled: bool,
    expected_revision: i64,
    idempotency_key: String,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<ToggleModuleResult, ApiError> {
    let response: ToggleModuleResponse = request(
        TOGGLE_MODULE_MUTATION,
        ToggleModuleVariables {
            module_slug,
            enabled,
            expected_revision,
            idempotency_key,
        },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.toggle_module)
}

pub async fn module_operation_recovery_plan(
    operation_id: String,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<Option<ModuleOperationRecoveryPlan>, ApiError> {
    let response: ModuleOperationRecoveryPlanResponse = request(
        MODULE_OPERATION_RECOVERY_PLAN_QUERY,
        ModuleOperationRecoveryPlanVariables { operation_id },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.module_operation_recovery_plan)
}

pub async fn failed_module_operation_recovery_plans(
    module_slug: Option<String>,
    limit: Option<i32>,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<Vec<ModuleOperationRecoveryPlan>, ApiError> {
    let response: FailedModuleOperationRecoveryPlansResponse = request(
        FAILED_MODULE_OPERATION_RECOVERY_PLANS_QUERY,
        FailedModuleOperationRecoveryPlansVariables { module_slug, limit },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.failed_module_operation_recovery_plans)
}

pub async fn retry_failed_module_operation_post_hook(
    operation_id: String,
    idempotency_key: String,
    expected_revision: i64,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<ModuleOperationRecoveryPlan, ApiError> {
    let response: RetryFailedModuleOperationPostHookResponse = request(
        RETRY_FAILED_MODULE_OPERATION_POST_HOOK_MUTATION,
        ModuleOperationRecoveryMutationVariables {
            operation_id,
            idempotency_key,
            expected_revision,
        },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.retry_failed_module_operation_post_hook)
}

pub async fn compensate_failed_module_operation(
    operation_id: String,
    idempotency_key: String,
    expected_revision: i64,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<TenantModule, ApiError> {
    let response: CompensateFailedModuleOperationResponse = request(
        COMPENSATE_FAILED_MODULE_OPERATION_MUTATION,
        ModuleOperationRecoveryMutationVariables {
            operation_id,
            idempotency_key,
            expected_revision,
        },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.compensate_failed_module_operation)
}

pub async fn update_module_settings(
    module_slug: String,
    settings: String,
    expected_revision: i64,
    idempotency_key: String,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<TenantModule, ApiError> {
    let response: UpdateModuleSettingsResponse = request(
        UPDATE_MODULE_SETTINGS_MUTATION,
        UpdateModuleSettingsVariables {
            module_slug,
            settings,
            expected_revision,
            idempotency_key,
        },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.update_module_settings)
}

pub async fn install_module(
    slug: String,
    version: String,
    expected_revision: i64,
    idempotency_key: String,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<BuildJob, ApiError> {
    let response: InstallModuleResponse = request(
        INSTALL_MODULE_MUTATION,
        InstallModuleVariables {
            slug,
            version,
            expected_revision,
            idempotency_key,
        },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.install_module)
}

pub async fn uninstall_module(
    slug: String,
    expected_revision: i64,
    idempotency_key: String,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<BuildJob, ApiError> {
    let response: UninstallModuleResponse = request(
        UNINSTALL_MODULE_MUTATION,
        UninstallModuleVariables {
            slug,
            expected_revision,
            idempotency_key,
        },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.uninstall_module)
}

pub async fn upgrade_module(
    slug: String,
    version: String,
    expected_revision: i64,
    idempotency_key: String,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<BuildJob, ApiError> {
    let response: UpgradeModuleResponse = request(
        UPGRADE_MODULE_MUTATION,
        UpgradeModuleVariables {
            slug,
            version,
            expected_revision,
            idempotency_key,
        },
        token,
        tenant_slug,
    )
    .await?;
    Ok(response.upgrade_module)
}

pub async fn validate_registry_publish_request(
    request_id: String,
    dry_run: bool,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<RegistryMutationResult, ApiError> {
    let token = token.ok_or(ApiError::Unauthorized)?;
    validate_registry_publish_request_native(
        token,
        tenant_slug.unwrap_or_default(),
        request_id,
        dry_run,
    )
    .await
    .map_err(|error| ApiError::Graphql(error.to_string()))
}

pub async fn fetch_registry_publish_request_status(
    request_id: String,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<RegistryPublishStatus, ApiError> {
    let token = token.ok_or(ApiError::Unauthorized)?;
    fetch_registry_publish_request_status_native(token, tenant_slug.unwrap_or_default(), request_id)
        .await
        .map_err(|error| ApiError::Graphql(error.to_string()))
}

pub async fn approve_registry_publish_request(
    request_id: String,
    reason: Option<String>,
    reason_code: Option<String>,
    dry_run: bool,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<RegistryMutationResult, ApiError> {
    let token = token.ok_or(ApiError::Unauthorized)?;
    approve_registry_publish_request_native(
        token,
        tenant_slug.unwrap_or_default(),
        request_id,
        reason,
        reason_code,
        dry_run,
    )
    .await
    .map_err(|error| ApiError::Graphql(error.to_string()))
}

pub async fn reject_registry_publish_request(
    request_id: String,
    reason: String,
    reason_code: String,
    dry_run: bool,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<RegistryMutationResult, ApiError> {
    let token = token.ok_or(ApiError::Unauthorized)?;
    reject_registry_publish_request_native(
        token,
        tenant_slug.unwrap_or_default(),
        request_id,
        reason,
        reason_code,
        dry_run,
    )
    .await
    .map_err(|error| ApiError::Graphql(error.to_string()))
}

pub async fn request_changes_registry_publish_request(
    request_id: String,
    reason: String,
    reason_code: String,
    dry_run: bool,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<RegistryMutationResult, ApiError> {
    let token = token.ok_or(ApiError::Unauthorized)?;
    request_changes_registry_publish_request_native(
        token,
        tenant_slug.unwrap_or_default(),
        request_id,
        reason,
        reason_code,
        dry_run,
    )
    .await
    .map_err(|error| ApiError::Graphql(error.to_string()))
}

pub async fn hold_registry_publish_request(
    request_id: String,
    reason: String,
    reason_code: String,
    dry_run: bool,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<RegistryMutationResult, ApiError> {
    let token = token.ok_or(ApiError::Unauthorized)?;
    hold_registry_publish_request_native(
        token,
        tenant_slug.unwrap_or_default(),
        request_id,
        reason,
        reason_code,
        dry_run,
    )
    .await
    .map_err(|error| ApiError::Graphql(error.to_string()))
}

pub async fn resume_registry_publish_request(
    request_id: String,
    reason: String,
    reason_code: String,
    dry_run: bool,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<RegistryMutationResult, ApiError> {
    let token = token.ok_or(ApiError::Unauthorized)?;
    resume_registry_publish_request_native(
        token,
        tenant_slug.unwrap_or_default(),
        request_id,
        reason,
        reason_code,
        dry_run,
    )
    .await
    .map_err(|error| ApiError::Graphql(error.to_string()))
}

pub async fn transfer_registry_owner(
    slug: String,
    new_owner_user_id: String,
    reason: String,
    reason_code: String,
    dry_run: bool,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<RegistryMutationResult, ApiError> {
    let token = token.ok_or(ApiError::Unauthorized)?;
    transfer_registry_owner_native(
        token,
        tenant_slug.unwrap_or_default(),
        slug,
        new_owner_user_id,
        reason,
        reason_code,
        dry_run,
    )
    .await
    .map_err(|error| ApiError::Graphql(error.to_string()))
}

pub async fn yank_registry_release(
    slug: String,
    version: String,
    reason: String,
    reason_code: String,
    dry_run: bool,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<RegistryMutationResult, ApiError> {
    let token = token.ok_or(ApiError::Unauthorized)?;
    yank_registry_release_native(
        token,
        tenant_slug.unwrap_or_default(),
        slug,
        version,
        reason,
        reason_code,
        dry_run,
    )
    .await
    .map_err(|error| ApiError::Graphql(error.to_string()))
}

pub async fn unyank_registry_release(
    slug: String,
    version: String,
    reason: String,
    reason_code: String,
    dry_run: bool,
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<RegistryMutationResult, ApiError> {
    let token = token.ok_or(ApiError::Unauthorized)?;
    unyank_registry_release_native(
        token,
        tenant_slug.unwrap_or_default(),
        slug,
        version,
        reason,
        reason_code,
        dry_run,
    )
    .await
    .map_err(|error| ApiError::Graphql(error.to_string()))
}

const TRANSITION_CHECKPOINT_QUERY: &str = r#"
query GetTransitionCheckpoint($opId: UUID!) {
    moduleTransitionCheckpoint(operationId: $opId) {
        operationId
        revision
        moduleSlug
        tenantId
        predecessorDigest
        candidateDigest
        state
        stateDetails
        securityEpoch
        recoveryAttemptCount
        createdAt
        updatedAt
    }
}
"#;

const ACTIVE_MODULE_TRANSITIONS_QUERY: &str = r#"
query ActiveModuleTransitions {
    activeModuleTransitions {
        operationId
        revision
        moduleSlug
        tenantId
        predecessorDigest
        candidateDigest
        state
        stateDetails
        securityEpoch
        recoveryAttemptCount
        createdAt
        updatedAt
    }
}
"#;

const RETENTION_HOLDS_QUERY: &str = r#"
query GetRetentionHolds {
    moduleRetentionHolds {
        holdId
        targetType
        targetIdentity
        kind
        createdAt
    }
}
"#;

const FINALIZE_TRANSITION_MUTATION: &str = r#"
mutation FinalizeTransition($opId: UUID!, $expectedRevision: Int!, $idempotencyKey: UUID!) {
    finalizeModuleTransition(operationId: $opId, expectedRevision: $expectedRevision, idempotencyKey: $idempotencyKey) {
        operationId
        revision
        moduleSlug
        tenantId
        predecessorDigest
        candidateDigest
        state
        stateDetails
        securityEpoch
        recoveryAttemptCount
        createdAt
        updatedAt
    }
}
"#;

pub async fn fetch_transition_checkpoint(
    token: Option<String>,
    tenant_slug: Option<String>,
    operation_id: String,
) -> Result<Option<rustok_api::ModuleTransitionCheckpointView>, ApiError> {
    match selected_transport_path() {
        UiTransportPath::NativeServer => module_transition_checkpoint_native(operation_id)
            .await
            .map_err(map_server_fn_error),
        UiTransportPath::Graphql => {
            let response: ModuleTransitionCheckpointResponse = request(
                TRANSITION_CHECKPOINT_QUERY,
                serde_json::json!({ "opId": operation_id }),
                token,
                tenant_slug,
            )
            .await?;
            Ok(response.checkpoint)
        }
    }
}

pub async fn fetch_retention_holds(
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<Vec<rustok_api::ModuleRetentionHoldView>, ApiError> {
    match selected_transport_path() {
        UiTransportPath::NativeServer => module_retention_holds_native()
            .await
            .map_err(map_server_fn_error),
        UiTransportPath::Graphql => {
            let response: ModuleRetentionHoldsResponse = request(
                RETENTION_HOLDS_QUERY,
                serde_json::json!({}),
                token,
                tenant_slug,
            )
            .await?;
            Ok(response.holds)
        }
    }
}

pub async fn finalize_module_transition(
    token: Option<String>,
    tenant_slug: Option<String>,
    operation_id: String,
    expected_revision: i64,
    idempotency_key: String,
) -> Result<rustok_api::ModuleTransitionCheckpointView, ApiError> {
    match selected_transport_path() {
        UiTransportPath::NativeServer => {
            finalize_module_transition_native(operation_id, expected_revision, idempotency_key)
                .await
                .map_err(map_server_fn_error)
        }
        UiTransportPath::Graphql => {
            let response: FinalizeModuleTransitionResponse = request(
                FINALIZE_TRANSITION_MUTATION,
                serde_json::json!({
                    "opId": operation_id,
                    "expectedRevision": expected_revision,
                    "idempotencyKey": idempotency_key,
                }),
                token,
                tenant_slug,
            )
            .await?;
            Ok(response.checkpoint)
        }
    }
}

pub async fn fetch_active_transitions(
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<Vec<rustok_api::ModuleTransitionCheckpointView>, ApiError> {
    match selected_transport_path() {
        UiTransportPath::NativeServer => active_module_transitions_native()
            .await
            .map_err(map_server_fn_error),
        UiTransportPath::Graphql => {
            let response: ActiveModuleTransitionsResponse = request(
                ACTIVE_MODULE_TRANSITIONS_QUERY,
                serde_json::json!({}),
                token,
                tenant_slug,
            )
            .await?;
            Ok(response.active_transitions)
        }
    }
}

pub async fn rollback_tenant_artifact(
    token: Option<String>,
    tenant_slug: Option<String>,
    installation_id: String,
    expected_revision: i64,
    reason: String,
    target_capability_grant_revision: i64,
    idempotency_key: String,
) -> Result<ArtifactRollback, ApiError> {
    match selected_transport_path() {
        UiTransportPath::NativeServer => rollback_tenant_artifact_native(
            installation_id,
            expected_revision,
            reason,
            target_capability_grant_revision,
            idempotency_key,
        )
        .await
        .map_err(map_server_fn_error),
        UiTransportPath::Graphql => {
            let response: RollbackTenantArtifactResponse = request(
                ROLLBACK_TENANT_ARTIFACT_MUTATION,
                serde_json::json!({
                    "installationId": installation_id,
                    "expectedRevision": expected_revision,
                    "reason": reason,
                    "idempotencyKey": idempotency_key,
                    "targetCapabilityGrantRevision": target_capability_grant_revision,
                }),
                token,
                tenant_slug,
            )
            .await?;
            Ok(response.rollback)
        }
    }
}

pub async fn rollback_module_transition(
    token: Option<String>,
    tenant_slug: Option<String>,
    operation_id: String,
    expected_revision: i64,
    reason: String,
    idempotency_key: String,
) -> Result<ArtifactRollback, ApiError> {
    match selected_transport_path() {
        UiTransportPath::NativeServer => rollback_module_transition_native(
            operation_id,
            expected_revision,
            reason,
            idempotency_key,
        )
        .await
        .map_err(map_server_fn_error),
        UiTransportPath::Graphql => {
            let response: RollbackModuleTransitionResponse = request(
                ROLLBACK_MODULE_TRANSITION_MUTATION,
                serde_json::json!({
                    "operationId": operation_id,
                    "expectedRevision": expected_revision,
                    "reason": reason,
                    "idempotencyKey": idempotency_key,
                }),
                token,
                tenant_slug,
            )
            .await?;
            Ok(response.rollback)
        }
    }
}

#[cfg(all(test, feature = "ssr"))]
mod inventory_tests {
    use super::{ModuleInventoryPage, ModuleInventoryPageRequest, read_module_inventory};

    fn load_page(
        request: ModuleInventoryPageRequest,
        changed: bool,
    ) -> ModuleInventoryPage<String> {
        let total_count = 121;
        let end = (request.offset + request.limit).min(total_count);
        let fingerprint = if changed && request.offset > 0 {
            'b'
        } else {
            'a'
        };
        let snapshot = format!("sha256:{}", fingerprint.to_string().repeat(64));
        if request.offset > 0 {
            assert_eq!(request.snapshot, Some(format!("sha256:{}", "a".repeat(64))));
        }
        ModuleInventoryPage {
            rows: (request.offset..end)
                .map(|id| format!("test_{id:03}"))
                .collect(),
            snapshot,
            total_count,
        }
    }

    #[tokio::test]
    async fn inventory_assembles_complete_pages_and_rejects_snapshot_drift() {
        let stable = read_module_inventory(
            |request| async move { Ok(load_page(request, false)) },
            String::as_str,
        )
        .await
        .unwrap();
        assert_eq!(stable.len(), 121);
        assert!(
            read_module_inventory(
                |request| async move { Ok(load_page(request, true)) },
                String::as_str,
            )
            .await
            .is_err()
        );
    }
}

#[cfg(test)]
mod navigation_tests {
    use super::{ModuleNavigationPage, ModuleNavigationPageInfo, ModuleNavigationRead};

    fn page(offset: usize, total: usize, revision: char) -> ModuleNavigationPage {
        let end = (offset + 100).min(total);
        ModuleNavigationPage {
            enabled_slugs: (offset..end).map(|id| format!("test_{id:03}")).collect(),
            snapshot: format!("sha256:{}", revision.to_string().repeat(64)),
            page_info: ModuleNavigationPageInfo {
                total_count: total,
                has_next_page: end < total,
            },
        }
    }

    #[test]
    fn navigation_assembles_more_than_one_page_without_mixing_snapshots() {
        let mut read = ModuleNavigationRead::default();
        assert!(read.append(page(0, 121, 'a')).unwrap());
        assert!(!read.append(page(100, 121, 'a')).unwrap());
        assert_eq!(read.slugs.len(), 121);

        let mut changed = ModuleNavigationRead::default();
        assert!(changed.append(page(0, 121, 'a')).unwrap());
        assert!(changed.append(page(100, 121, 'b')).is_err());
    }

    #[test]
    fn navigation_rejects_duplicate_and_incomplete_batches() {
        let mut read = ModuleNavigationRead::default();
        assert!(read.append(page(0, 121, 'a')).unwrap());
        let mut duplicate = page(100, 121, 'a');
        duplicate.enabled_slugs[20] = "test_000".to_owned();
        assert!(read.append(duplicate).is_err());
        assert_eq!(read.slugs.len(), 100);
        assert_eq!(read.seen.len(), 100);
        assert!(read.append(page(100, 122, 'a')).is_err());
        let mut invalid = page(100, 121, 'a');
        invalid.enabled_slugs[20] = "_invalid".to_owned();
        assert!(read.append(invalid).is_err());
        assert_eq!(read.slugs.len(), 100);
        assert_eq!(read.seen.len(), 100);
        assert!(!read.append(page(100, 121, 'a')).unwrap());
        assert!(
            !ModuleNavigationRead::default()
                .append(page(0, 0, 'a'))
                .unwrap()
        );
    }
}
