use crate::entities::module::{
    BuildJob, InstalledModule, MarketplaceModule, ModuleCompositionSnapshot, ModuleInfo,
    ModuleOperationRecoveryPlan, TenantModule, ToggleModuleResult,
};
pub use crate::entities::module::{RegistryMutationResult, RegistryPublishStatus};
use rustok_api::module_registry_contract::ModuleInventoryPage;
use serde::{Deserialize, Serialize};

/// Exact operator-reviewed registry command. Reuse the key only for the same
/// request, revision, action and semantic payload.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RegistryPublishReviewInput {
    pub expected_publisher_id: Option<String>,
    pub request_id: String,
    pub expected_revision: i64,
    pub reason: String,
    pub reason_code: String,
    pub dry_run: bool,
    pub idempotency_key: String,
}

pub const MODULE_NAVIGATION_SLUGS_QUERY: &str = "query ModuleNavigation($pagination: PaginationInput!, $snapshot: String) { moduleNavigation(pagination: $pagination, snapshot: $snapshot) { enabledSlugs snapshot pageInfo { totalCount hasNextPage } } }";

pub const MODULE_REGISTRY_QUERY: &str = "query ModuleRegistry($offset: Int!, $limit: Int!, $snapshot: String) { moduleRegistry(offset: $offset, limit: $limit, snapshot: $snapshot) { snapshot totalCount rows { moduleSlug name description version kind dependencies enabled lifecycleRevision ownership trustLevel hasAdminUi hasStorefrontUi uiClassification recommendedAdminSurfaces showcaseAdminSurfaces } } }";

pub const INSTALLED_MODULES_QUERY: &str = "query InstalledModules($offset: Int!, $limit: Int!, $snapshot: String) { installedModules(offset: $offset, limit: $limit, snapshot: $snapshot) { snapshot totalCount rows { slug source crateName version required dependencies } } }";

pub const MODULE_DEPLOYMENT_QUERY: &str = "query ModuleDeployment { moduleDeployment { compositionRevision hostMode hostProfile configuredProfile embeddedAdmin embeddedStorefront admin { id stack publicOrigin configuredStandalone } storefronts { id stack publicOrigin configuredStandalone } } }";

#[derive(serde::Deserialize)]
pub struct ModuleDeploymentResponse {
    #[serde(rename = "moduleDeployment")]
    pub module_deployment: Option<rustok_api::module_composition::ModuleDeploymentView>,
}

pub const MODULE_COMPOSITION_SNAPSHOT_QUERY: &str =
    "query ModuleCompositionSnapshot { moduleCompositionSnapshot { revision } }";

pub const MODULE_DEPENDENCY_PREVIEW_QUERY: &str = "query ModuleDependencyPreview($slug: String!, $action: ModuleDependencyAction!, $version: String) { moduleDependencyPreview(slug: $slug, action: $action, version: $version) { revision missingDependencies blockingDependents retainedDependencies blockedReason } }";

pub const TENANT_MODULES_QUERY: &str = "query TenantModules($offset: Int!, $limit: Int!, $snapshot: String) { tenantModules(offset: $offset, limit: $limit, snapshot: $snapshot) { snapshot totalCount rows { moduleSlug enabled settings revision } } }";

pub const MARKETPLACE_QUERY: &str = "query Marketplace($search: String, $category: String, $tag: String, $source: String, $trustLevel: String, $onlyCompatible: Boolean, $installedOnly: Boolean) { marketplace(search: $search, category: $category, tag: $tag, source: $source, trustLevel: $trustLevel, onlyCompatible: $onlyCompatible, installedOnly: $installedOnly) { slug name latestVersion description source kind category tags iconUrl bannerUrl screenshots crateName dependencies ownership trustLevel rustokMinVersion rustokMaxVersion publisher checksumSha256 signaturePresent versions { version changelog yanked publishedAt checksumSha256 signaturePresent } hasAdminUi hasStorefrontUi uiClassification compatible recommendedAdminSurfaces showcaseAdminSurfaces settingsSchema { key type required requiredModules defaultValue description min max options objectKeys itemType shape } installed installedVersion updateAvailable } }";

pub const MARKETPLACE_MODULE_QUERY: &str = "query MarketplaceModule($slug: String!) { marketplaceModule(slug: $slug) { slug name latestVersion description source kind category tags iconUrl bannerUrl screenshots crateName dependencies ownership trustLevel rustokMinVersion rustokMaxVersion publisher checksumSha256 signaturePresent versions { version changelog yanked publishedAt checksumSha256 signaturePresent } hasAdminUi hasStorefrontUi uiClassification registryLifecycle { ownerBinding { revision owner boundBy boundAt updatedAt } latestRequest { id revision status requestedBy publisher approvedBy rejectedBy rejectionReason changesRequestedBy changesRequestedReason changesRequestedReasonCode changesRequestedAt heldBy heldReason heldReasonCode heldAt heldFromStatus warnings errors createdAt updatedAt publishedAt } latestRelease { revision version status publisher checksumSha256 publishedAt yankedReason yankedBy yankedAt } recentEvents { id eventType actor publisher payload { reason reasonCode detail version stageKey attemptNumber warnings errors mode automatedChecks { key status detail } ownerTransition { previousOwner newOwner boundBy } } createdAt } followUpGates { key status detail updatedAt } validationStages { key status detail attemptNumber updatedAt startedAt finishedAt executionMode runnable requiresManualConfirmation allowedTerminalReasonCodes suggestedPassReasonCode suggestedFailureReasonCode suggestedBlockedReasonCode } governanceActions { key reasonRequired reasonCodeRequired reasonCodes destructive } } compatible recommendedAdminSurfaces showcaseAdminSurfaces settingsSchema { key type required requiredModules defaultValue description min max options objectKeys itemType shape } installed installedVersion updateAvailable } }";

pub const MARKETPLACE_REGISTRY_FRESHNESS_QUERY: &str = "query MarketplaceRegistryFreshness { marketplaceRegistryFreshness { registryId status lastSuccessUnixMs consecutiveFailures } }";

pub const ACTIVE_BUILD_QUERY: &str = "query ActiveBuild { activeBuild { id status stage progress profile manifestRef manifestHash manifestRevision modulesDelta requestedBy reason logsUrl errorMessage startedAt createdAt updatedAt finishedAt } }";

pub const BUILD_HISTORY_QUERY: &str = "query BuildHistory($limit: Int!, $offset: Int!) { buildHistory(limit: $limit, offset: $offset) { id status stage progress profile manifestRef manifestHash manifestRevision modulesDelta requestedBy reason logsUrl errorMessage startedAt createdAt updatedAt finishedAt } }";

pub const BUILD_PROGRESS_SUBSCRIPTION: &str =
    "subscription BuildProgress { buildProgress { buildId status stage progress errorMessage } }";

pub const TOGGLE_MODULE_MUTATION: &str = "mutation ToggleModule($moduleSlug: String!, $enabled: Boolean!, $expectedRevision: Int!, $idempotencyKey: UUID!) { toggleModule(moduleSlug: $moduleSlug, enabled: $enabled, expectedRevision: $expectedRevision, idempotencyKey: $idempotencyKey) { moduleSlug enabled settings revision } }";

pub const MODULE_OPERATION_RECOVERY_PLAN_QUERY: &str = "query ModuleOperationRecoveryPlan($operationId: UUID!) { moduleOperationRecoveryPlan(operationId: $operationId) { operationId tenantId moduleSlug requestedEnabled previousEffectiveEnabled status issue retryable recommendedAction correlationId requestedBy errorMessage } }";

pub const FAILED_MODULE_OPERATION_RECOVERY_PLANS_QUERY: &str = "query FailedModuleOperationRecoveryPlans($moduleSlug: String, $limit: Int) { failedModuleOperationRecoveryPlans(moduleSlug: $moduleSlug, limit: $limit) { operationId tenantId moduleSlug requestedEnabled previousEffectiveEnabled status issue retryable recommendedAction correlationId requestedBy errorMessage } }";

pub const RETRY_FAILED_MODULE_OPERATION_POST_HOOK_MUTATION: &str = "mutation RetryFailedModuleOperationPostHook($operationId: UUID!, $idempotencyKey: UUID!, $expectedRevision: Int!) { retryFailedModuleOperationPostHook(operationId: $operationId, idempotencyKey: $idempotencyKey, expectedRevision: $expectedRevision) { operationId tenantId moduleSlug requestedEnabled previousEffectiveEnabled status issue retryable recommendedAction correlationId requestedBy errorMessage } }";

pub const COMPENSATE_FAILED_MODULE_OPERATION_MUTATION: &str = "mutation CompensateFailedModuleOperation($operationId: UUID!, $idempotencyKey: UUID!, $expectedRevision: Int!) { compensateFailedModuleOperation(operationId: $operationId, idempotencyKey: $idempotencyKey, expectedRevision: $expectedRevision) { moduleSlug enabled settings revision } }";

pub const UPDATE_MODULE_SETTINGS_MUTATION: &str = "mutation UpdateModuleSettings($moduleSlug: String!, $settings: String!, $expectedRevision: Int!, $idempotencyKey: UUID!) { updateModuleSettings(moduleSlug: $moduleSlug, settings: $settings, expectedRevision: $expectedRevision, idempotencyKey: $idempotencyKey) { moduleSlug enabled settings revision } }";

pub const INSTALL_MODULE_MUTATION: &str = "mutation InstallModule($slug: String!, $version: String!, $expectedRevision: Int!, $idempotencyKey: UUID!) { installModule(slug: $slug, version: $version, expectedRevision: $expectedRevision, idempotencyKey: $idempotencyKey) { id status stage progress profile manifestRef manifestHash manifestRevision modulesDelta requestedBy reason logsUrl errorMessage startedAt createdAt updatedAt finishedAt } }";

#[cfg(feature = "ssr")]
pub const REGISTRY_OWNER_TRANSFER_REASON_CODES: &[&str] = &[
    "maintenance_handoff",
    "team_restructure",
    "publisher_rotation",
    "security_emergency",
    "governance_override",
    "other",
];

#[cfg(feature = "ssr")]
pub const REGISTRY_YANK_REASON_CODES: &[&str] = &[
    "security",
    "legal",
    "malware",
    "critical_regression",
    "rollback",
    "other",
];

pub const UNINSTALL_MODULE_MUTATION: &str = "mutation UninstallModule($slug: String!, $expectedRevision: Int!, $idempotencyKey: UUID!) { uninstallModule(slug: $slug, expectedRevision: $expectedRevision, idempotencyKey: $idempotencyKey) { id status stage progress profile manifestRef manifestHash manifestRevision modulesDelta requestedBy reason logsUrl errorMessage startedAt createdAt updatedAt finishedAt } }";

pub const UPGRADE_MODULE_MUTATION: &str = "mutation UpgradeModule($slug: String!, $version: String!, $expectedRevision: Int!, $idempotencyKey: UUID!) { upgradeModule(slug: $slug, version: $version, expectedRevision: $expectedRevision, idempotencyKey: $idempotencyKey) { id status stage progress profile manifestRef manifestHash manifestRevision modulesDelta requestedBy reason logsUrl errorMessage startedAt createdAt updatedAt finishedAt } }";

pub const ROLLBACK_TENANT_ARTIFACT_MUTATION: &str = "mutation RollbackTenantArtifact($installationId: UUID!, $expectedRevision: Int!, $reason: String!, $idempotencyKey: UUID!, $targetCapabilityGrantRevision: Int!) { rollbackTenantArtifact(installationId: $installationId, expectedRevision: $expectedRevision, reason: $reason, idempotencyKey: $idempotencyKey, targetCapabilityGrantRevision: $targetCapabilityGrantRevision) { operationId sourceInstallationId targetInstallationId sourceRevision targetRevision } }";

pub const ROLLBACK_MODULE_TRANSITION_MUTATION: &str = "mutation RollbackModuleTransition($operationId: UUID!, $expectedRevision: Int!, $reason: String!, $idempotencyKey: UUID!) { rollbackModuleTransition(operationId: $operationId, expectedRevision: $expectedRevision, reason: $reason, idempotencyKey: $idempotencyKey) { operationId sourceInstallationId targetInstallationId sourceRevision targetRevision } }";

#[cfg(feature = "ssr")]
pub const REGISTRY_MUTATION_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleNavigationSlugsResponse {
    pub module_navigation: ModuleNavigationPage,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleNavigationPage {
    pub enabled_slugs: Vec<String>,
    pub snapshot: String,
    pub page_info: ModuleNavigationPageInfo,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleNavigationPageInfo {
    pub total_count: usize,
    pub has_next_page: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ModuleRegistryResponse {
    #[serde(rename = "moduleRegistry")]
    pub module_registry: ModuleInventoryPage<ModuleInfo>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct InstalledModulesResponse {
    #[serde(rename = "installedModules")]
    pub installed_modules: ModuleInventoryPage<InstalledModule>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ModuleCompositionSnapshotResponse {
    #[serde(rename = "moduleCompositionSnapshot")]
    pub module_composition_snapshot: ModuleCompositionSnapshot,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ModuleDependencyAction {
    Install,
    Uninstall,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleDependencyPreview {
    pub revision: i64,
    pub missing_dependencies: Vec<String>,
    pub blocking_dependents: Vec<String>,
    pub retained_dependencies: Vec<String>,
    pub blocked_reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleDependencyPreviewResponse {
    pub module_dependency_preview: ModuleDependencyPreview,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TenantModulesResponse {
    #[serde(rename = "tenantModules")]
    pub tenant_modules: ModuleInventoryPage<TenantModule>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct MarketplaceResponse {
    pub marketplace: Vec<MarketplaceModule>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct MarketplaceModuleResponse {
    #[serde(rename = "marketplaceModule")]
    pub marketplace_module: Option<MarketplaceModule>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct MarketplaceRegistryFreshnessResponse {
    #[serde(rename = "marketplaceRegistryFreshness")]
    pub marketplace_registry_freshness: Vec<rustok_api::MarketplaceRegistryFreshness>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ActiveBuildResponse {
    #[serde(rename = "activeBuild")]
    pub active_build: Option<BuildJob>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BuildHistoryResponse {
    #[serde(rename = "buildHistory")]
    pub build_history: Vec<BuildJob>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct BuildProgressEvent {
    #[serde(rename = "buildId")]
    pub build_id: String,
    pub status: String,
    pub stage: String,
    pub progress: i32,
    #[serde(rename = "errorMessage")]
    pub error_message: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ToggleModuleResponse {
    #[serde(rename = "toggleModule")]
    pub toggle_module: ToggleModuleResult,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ModuleOperationRecoveryPlanResponse {
    #[serde(rename = "moduleOperationRecoveryPlan")]
    pub module_operation_recovery_plan: Option<ModuleOperationRecoveryPlan>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct FailedModuleOperationRecoveryPlansResponse {
    #[serde(rename = "failedModuleOperationRecoveryPlans")]
    pub failed_module_operation_recovery_plans: Vec<ModuleOperationRecoveryPlan>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RetryFailedModuleOperationPostHookResponse {
    #[serde(rename = "retryFailedModuleOperationPostHook")]
    pub retry_failed_module_operation_post_hook: ModuleOperationRecoveryPlan,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CompensateFailedModuleOperationResponse {
    #[serde(rename = "compensateFailedModuleOperation")]
    pub compensate_failed_module_operation: TenantModule,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct UpdateModuleSettingsResponse {
    #[serde(rename = "updateModuleSettings")]
    pub update_module_settings: TenantModule,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct InstallModuleResponse {
    #[serde(rename = "installModule")]
    pub install_module: BuildJob,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct UninstallModuleResponse {
    #[serde(rename = "uninstallModule")]
    pub uninstall_module: BuildJob,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct UpgradeModuleResponse {
    #[serde(rename = "upgradeModule")]
    pub upgrade_module: BuildJob,
}

#[derive(Clone, Debug, Serialize)]
pub struct ToggleModuleVariables {
    #[serde(rename = "moduleSlug")]
    pub module_slug: String,
    pub enabled: bool,
    #[serde(rename = "expectedRevision")]
    pub expected_revision: i64,
    #[serde(rename = "idempotencyKey")]
    pub idempotency_key: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct ModuleOperationRecoveryPlanVariables {
    #[serde(rename = "operationId")]
    pub operation_id: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct ModuleOperationRecoveryMutationVariables {
    #[serde(rename = "operationId")]
    pub operation_id: String,
    #[serde(rename = "idempotencyKey")]
    pub idempotency_key: String,
    #[serde(rename = "expectedRevision")]
    pub expected_revision: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct FailedModuleOperationRecoveryPlansVariables {
    #[serde(rename = "moduleSlug")]
    pub module_slug: Option<String>,
    pub limit: Option<i32>,
}

#[derive(Clone, Debug, Serialize)]
pub struct UpdateModuleSettingsVariables {
    #[serde(rename = "moduleSlug")]
    pub module_slug: String,
    pub settings: String,
    #[serde(rename = "expectedRevision")]
    pub expected_revision: i64,
    #[serde(rename = "idempotencyKey")]
    pub idempotency_key: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct BuildHistoryVariables {
    pub limit: i32,
    pub offset: i32,
}

#[derive(Clone, Debug, Serialize)]
pub struct MarketplaceVariables {
    pub search: Option<String>,
    pub category: Option<String>,
    pub tag: Option<String>,
    pub source: Option<String>,
    #[serde(rename = "trustLevel")]
    pub trust_level: Option<String>,
    #[serde(rename = "onlyCompatible")]
    pub only_compatible: Option<bool>,
    #[serde(rename = "installedOnly")]
    pub installed_only: Option<bool>,
}

#[derive(Clone, Debug, Serialize)]
pub struct MarketplaceModuleVariables {
    pub slug: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct InstallModuleVariables {
    pub slug: String,
    pub version: String,
    #[serde(rename = "expectedRevision")]
    pub expected_revision: i64,
    #[serde(rename = "idempotencyKey")]
    pub idempotency_key: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct UninstallModuleVariables {
    pub slug: String,
    #[serde(rename = "expectedRevision")]
    pub expected_revision: i64,
    #[serde(rename = "idempotencyKey")]
    pub idempotency_key: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct UpgradeModuleVariables {
    pub slug: String,
    pub version: String,
    #[serde(rename = "expectedRevision")]
    pub expected_revision: i64,
    #[serde(rename = "idempotencyKey")]
    pub idempotency_key: String,
}

#[derive(Deserialize)]
pub struct ModuleTransitionCheckpointResponse {
    #[serde(rename = "moduleTransitionCheckpoint")]
    pub checkpoint: Option<rustok_api::ModuleTransitionCheckpointView>,
}

#[derive(Deserialize)]
pub struct ModuleRetentionHoldsResponse {
    #[serde(rename = "moduleRetentionHolds")]
    pub holds: Vec<rustok_api::ModuleRetentionHoldView>,
}

#[derive(Deserialize)]
pub struct FinalizeModuleTransitionResponse {
    #[serde(rename = "finalizeModuleTransition")]
    pub checkpoint: rustok_api::ModuleTransitionCheckpointView,
}

#[derive(Deserialize)]
pub struct ActiveModuleTransitionsResponse {
    #[serde(rename = "activeModuleTransitions")]
    pub active_transitions: Vec<rustok_api::ModuleTransitionCheckpointView>,
}

#[derive(Clone, Debug, Serialize)]
pub struct RollbackTenantArtifactVariables {
    #[serde(rename = "installationId")]
    pub installation_id: String,
    #[serde(rename = "expectedRevision")]
    pub expected_revision: i64,
    pub reason: String,
    #[serde(rename = "idempotencyKey")]
    pub idempotency_key: String,
    #[serde(rename = "targetCapabilityGrantRevision")]
    pub target_capability_grant_revision: i64,
}

#[derive(Deserialize)]
pub struct RollbackTenantArtifactResponse {
    #[serde(rename = "rollbackTenantArtifact")]
    pub rollback: rustok_api::ArtifactRollbackView,
}

#[derive(Deserialize)]
pub struct RollbackModuleTransitionResponse {
    #[serde(rename = "rollbackModuleTransition")]
    pub rollback: rustok_api::ArtifactRollbackView,
}

/// Validation admission binds the reviewed revision and explicit retry intent.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RegistryPublishValidationInput {
    pub request_id: String,
    pub expected_revision: i64,
    pub retry_rejected: bool,
    pub dry_run: bool,
    pub idempotency_key: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RegistryReleaseReviewInput {
    pub slug: String,
    pub version: String,
    pub expected_revision: i64,
    pub reason: String,
    pub reason_code: String,
    pub dry_run: bool,
    pub idempotency_key: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RegistryOwnerReviewInput {
    pub slug: String,
    pub new_owner_user_id: String,
    pub expected_revision: i64,
    pub reason: String,
    pub reason_code: String,
    pub dry_run: bool,
    pub idempotency_key: String,
}
