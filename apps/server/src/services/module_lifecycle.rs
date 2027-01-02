use std::sync::Arc;

use sea_orm::{DatabaseConnection, DbErr};
use thiserror::Error;

use rustok_api::{PortError, StaticTenantModuleView};
use rustok_core::ModuleRegistry;
use rustok_core::events::TransactionalEventWriter;
use rustok_distribution::registered_module_settings_schema;
use rustok_modules::{
    ControlPlaneInfrastructure, ModuleCommandContext, ModuleControlPlane, ModuleLifecycleDbWriter,
    ModuleLifecycleDbWriterError, ModuleLifecycleExecutionError, ModuleLifecycleRecoveryCommand,
    ModuleLifecycleSettingsCommand, ModuleLifecycleSettingsResult, ModuleLifecycleToggleCommand,
    ModuleOperationRecoveryError as ModulesRecoveryError, ModuleOperationRecoveryPlan,
    ModuleOperationStoreError, ModuleToggleValidationError, StaticSettingsPreparation,
};

use crate::modules::{ManifestError, ManifestManager};
use crate::services::platform_composition::PlatformCompositionService;

pub struct ModuleLifecycleService;

#[derive(Clone, Debug)]
pub struct ModuleLifecycleStateSnapshot {
    pub module_slug: String,
    pub enabled: bool,
    pub settings: serde_json::Value,
    pub operation_id: Option<uuid::Uuid>,
    pub revision: u64,
}

impl TryFrom<ModuleLifecycleStateSnapshot> for StaticTenantModuleView {
    type Error = &'static str;

    fn try_from(snapshot: ModuleLifecycleStateSnapshot) -> Result<Self, Self::Error> {
        Ok(Self {
            module_slug: snapshot.module_slug,
            enabled: snapshot.enabled,
            settings: snapshot.settings.to_string(),
            revision: i64::try_from(snapshot.revision)
                .map_err(|_| "static module lifecycle revision exceeds the browser-safe range")?,
        })
    }
}

impl From<ModuleLifecycleSettingsResult> for ModuleLifecycleStateSnapshot {
    fn from(state: ModuleLifecycleSettingsResult) -> Self {
        Self {
            module_slug: state.module_slug,
            enabled: state.enabled,
            settings: state.settings,
            operation_id: None,
            revision: state.revision,
        }
    }
}

#[derive(Debug, Error)]
pub enum ModuleOperationRecoveryError {
    #[error("Module operation not found")]
    OperationNotFound,
    #[error("Module recovery command identity is invalid")]
    InvalidCommandIdentity,
    #[error("Module operation command context is invalid")]
    InvalidCommandContext,
    #[error("Module operation is not retryable: {0}")]
    NotRetryable(String),
    #[error(
        "Module operation override state mismatch: requested={requested_enabled}, current={current_enabled}"
    )]
    StateMismatch {
        requested_enabled: String,
        current_enabled: String,
    },
    #[error("Module post-hook retry failed: {0}")]
    PostHookFailed(String),
    #[error("Module operation idempotency key was reused for a different command")]
    IdempotencyConflict,
    #[error("Module lifecycle revision conflict: expected {expected}, current {current}")]
    RevisionConflict { expected: u64, current: u64 },
    #[error("Module lifecycle operation is already active")]
    OperationInProgress,
    #[error("Module lifecycle claim was lost")]
    ClaimLost,
    #[error("Database error: {0}")]
    Database(#[from] DbErr),
    #[error("Platform module policy error: {0}")]
    Policy(String),
    #[error("Toggle recovery failed: {0}")]
    Toggle(#[from] ToggleModuleError),
}

#[derive(Debug, Error)]
pub enum ToggleModuleError {
    #[error("the tenant has no grant for this native module")]
    TenantGrantDenied,
    #[error("Module lifecycle command identity is invalid")]
    InvalidCommandIdentity,
    #[error("Module lifecycle command context is invalid")]
    InvalidCommandContext,
    #[error("Module lifecycle idempotency key was reused for a different command")]
    IdempotencyConflict,
    #[error("Module lifecycle revision conflict: expected {expected}, current {current}")]
    RevisionConflict { expected: u64, current: u64 },
    #[error("Module lifecycle operation is already active")]
    OperationInProgress,
    #[error("Module lifecycle operation `{operation_id}` was orphaned")]
    OperationOrphaned { operation_id: uuid::Uuid },
    #[error("Module lifecycle claim was lost")]
    ClaimLost,
    #[error("Invalid module slug '{0}'")]
    InvalidModuleSlug(String),
    #[error("Unknown module")]
    UnknownModule,
    /// Core modules are part of the platform kernel and can never be disabled.
    /// See `ModuleKind::Core` and `DECISIONS/2026-02-19-module-kind-core-vs-optional.md`.
    #[error("Module '{0}' is a core platform module and cannot be disabled")]
    CoreModuleCannotBeDisabled(String),
    #[error("Missing module dependencies: {0}")]
    MissingDependencies(String),
    #[error("Module dependencies with incompatible versions: {0}")]
    IncompatibleDependencies(String),
    #[error("Module is required by: {0}")]
    HasDependents(String),
    #[error("Database error: {0}")]
    Database(#[from] DbErr),
    #[error("Module pre-hook failed: {0}")]
    PreHookFailed(String),
    #[error("Module post-hook failed: {0}")]
    PostHookFailed(String),
    #[error("Platform module policy error: {0}")]
    Policy(String),
    #[error("{0}")]
    Manifest(#[from] ManifestError),
    #[error("Settings migration required for module '{module_slug}': {reason}")]
    SettingsMigrationRequired { module_slug: String, reason: String },
    #[error("Module settings schema is unavailable: {0}")]
    SettingsSchemaUnavailable(String),
}

#[derive(Debug, Error)]
pub enum UpdateModuleSettingsError {
    #[error("Unknown module")]
    UnknownModule,
    #[error("Module '{0}' is not enabled for this tenant")]
    ModuleNotEnabled(String),
    #[error("Module settings must be a JSON object")]
    InvalidSettings,
    #[error("Compiled module settings schema is unavailable")]
    SettingsSchemaUnavailable,
    #[error("Module settings writes are paused during distribution rollout")]
    DistributionRolloutInProgress,
    #[error("Module settings idempotency key was reused for a different command")]
    IdempotencyConflict,
    #[error("Module settings changed since the reviewed snapshot")]
    SettingsSnapshotConflict,
    #[error("Module is not enabled for this tenant")]
    ModuleNotEnabledRecorded,
    #[error("Module lifecycle revision conflict: expected {expected}, current {current}")]
    RevisionConflict { expected: u64, current: u64 },
    #[error("Module lifecycle revision changed; reload the current module state")]
    RevisionConflictRecorded,
    #[error("Module lifecycle operation is already active")]
    OperationInProgress,
    #[error("{0}")]
    Validation(String),
    #[error("{0}")]
    Manifest(#[from] ManifestError),
    #[error("Platform module policy error: {0}")]
    Policy(String),
    #[error("Database error: {0}")]
    Database(#[from] DbErr),
}

impl ModuleLifecycleService {
    pub async fn toggle_module(
        db: &DatabaseConnection,
        events: Arc<dyn TransactionalEventWriter>,
        registry: &ModuleRegistry,
        tenant_id: uuid::Uuid,
        module_slug: &str,
        enabled: bool,
        context: ModuleCommandContext,
        expected_revision: u64,
    ) -> Result<ModuleLifecycleStateSnapshot, ToggleModuleError> {
        let manifest = PlatformCompositionService::active_manifest(db)
            .await
            .map_err(|error| ToggleModuleError::Policy(error.to_string()))?;
        let co_requisites = ManifestManager::module_policy_corequisites(&manifest)
            .map_err(|error| ToggleModuleError::Policy(error.to_string()))?;
        let infrastructure =
            ControlPlaneInfrastructure::default().with_transactional_event_writer(events);
        let mut writer = ModuleControlPlane::with_infrastructure(db.clone(), infrastructure)
            .lifecycle(registry, manifest.settings.default_enabled)
            .with_corequisites(co_requisites);
        if enabled {
            writer = writer.with_static_settings_schema_result(
                module_slug.to_string(),
                registered_module_settings_schema(registry, module_slug),
            );
        }
        let result = writer
            .toggle(ModuleLifecycleToggleCommand {
                tenant_id,
                module_slug: module_slug.to_string(),
                enabled,
                context,
                expected_revision,
            })
            .await
            .map_err(map_lifecycle_writer_error)?;
        let state = result.state.ok_or_else(|| {
            ToggleModuleError::Policy(
                "explicit module toggle did not persist a tenant override row".to_string(),
            )
        })?;
        let enabled = state.enabled.ok_or_else(|| {
            ToggleModuleError::Policy(
                "explicit module toggle did not record tenant enablement intent".to_string(),
            )
        })?;
        Ok(ModuleLifecycleStateSnapshot {
            module_slug: module_slug.to_string(),
            enabled,
            settings: result.settings,
            operation_id: result.operation_id,
            revision: result.revision,
        })
    }

    pub async fn module_operation_recovery_plan(
        db: &DatabaseConnection,
        tenant_id: uuid::Uuid,
        operation_id: uuid::Uuid,
    ) -> Result<ModuleOperationRecoveryPlan, ModuleOperationRecoveryError> {
        ModuleControlPlane::new(db.clone())
            .recovery_plan(tenant_id, operation_id)
            .await
            .map_err(map_module_recovery_error)
    }

    pub async fn failed_module_operation_recovery_plans(
        db: &DatabaseConnection,
        tenant_id: uuid::Uuid,
        module_slug: Option<&str>,
        limit: usize,
    ) -> Result<Vec<ModuleOperationRecoveryPlan>, ModuleOperationRecoveryError> {
        ModuleControlPlane::new(db.clone())
            .failed_recovery_plans(tenant_id, module_slug, limit)
            .await
            .map_err(map_module_recovery_error)
    }

    pub async fn retry_failed_post_hook_operation(
        db: &DatabaseConnection,
        events: Arc<dyn TransactionalEventWriter>,
        registry: &ModuleRegistry,
        tenant_id: uuid::Uuid,
        operation_id: uuid::Uuid,
        context: ModuleCommandContext,
        expected_revision: u64,
    ) -> Result<ModuleOperationRecoveryPlan, ModuleOperationRecoveryError> {
        let manifest = PlatformCompositionService::active_manifest(db)
            .await
            .map_err(|error| ModuleOperationRecoveryError::Policy(error.to_string()))?;
        let co_requisites = ManifestManager::module_policy_corequisites(&manifest)
            .map_err(|error| ModuleOperationRecoveryError::Policy(error.to_string()))?;
        let infrastructure =
            ControlPlaneInfrastructure::default().with_transactional_event_writer(events);
        let retry_operation = ModuleControlPlane::with_infrastructure(db.clone(), infrastructure)
            .lifecycle(registry, manifest.settings.default_enabled)
            .with_corequisites(co_requisites)
            .retry_post_hook(ModuleLifecycleRecoveryCommand {
                tenant_id,
                operation_id,
                context,
                expected_revision,
            })
            .await
            .map_err(map_lifecycle_writer_recovery_error)?;
        Ok(retry_operation)
    }

    pub async fn compensate_failed_operation(
        db: &DatabaseConnection,
        events: Arc<dyn TransactionalEventWriter>,
        registry: &ModuleRegistry,
        tenant_id: uuid::Uuid,
        operation_id: uuid::Uuid,
        context: ModuleCommandContext,
        expected_revision: u64,
    ) -> Result<ModuleLifecycleStateSnapshot, ModuleOperationRecoveryError> {
        let manifest = PlatformCompositionService::active_manifest(db)
            .await
            .map_err(|error| ModuleOperationRecoveryError::Policy(error.to_string()))?;
        let co_requisites = ManifestManager::module_policy_corequisites(&manifest)
            .map_err(|error| ModuleOperationRecoveryError::Policy(error.to_string()))?;
        let infrastructure =
            ControlPlaneInfrastructure::default().with_transactional_event_writer(events);
        let mut writer = ModuleControlPlane::with_infrastructure(db.clone(), infrastructure)
            .lifecycle(registry, manifest.settings.default_enabled)
            .with_corequisites(co_requisites);
        let plan = writer
            .recovery_plan(tenant_id, operation_id)
            .await
            .map_err(map_lifecycle_writer_recovery_error)?;
        if !plan.requested_enabled {
            let schema = registered_module_settings_schema(registry, &plan.module_slug);
            writer = writer.with_static_settings_schema_result(plan.module_slug, schema);
        }
        let result = writer
            .compensate_failed_operation(ModuleLifecycleRecoveryCommand {
                tenant_id,
                operation_id,
                context,
                expected_revision,
            })
            .await
            .map_err(map_lifecycle_writer_recovery_error)?;
        let module_slug = result.module_slug;
        let policy = writer
            .effective_policy(tenant_id)
            .await
            .map_err(map_lifecycle_writer_recovery_error)?;
        let (enabled, settings) = match result.state {
            // A restored "no recorded intent" state falls back to the
            // effective policy, exactly like a missing row.
            Some(state) => (
                state
                    .enabled
                    .unwrap_or_else(|| policy.contains(&module_slug)),
                result.settings,
            ),
            None => (policy.contains(&module_slug), result.settings),
        };
        Ok(ModuleLifecycleStateSnapshot {
            module_slug,
            enabled,
            settings,
            operation_id: result.operation_id,
            revision: result.revision,
        })
    }

    #[tracing::instrument(
        skip(db, events, registry, settings, context),
        fields(tenant_id = %tenant_id, module_slug = %module_slug, expected_revision = %expected_revision),
        err
    )]
    pub async fn update_module_settings(
        db: &DatabaseConnection,
        events: Arc<dyn TransactionalEventWriter>,
        registry: &ModuleRegistry,
        tenant_id: uuid::Uuid,
        module_slug: &str,
        settings: serde_json::Value,
        context: ModuleCommandContext,
        expected_revision: u64,
    ) -> Result<ModuleLifecycleStateSnapshot, UpdateModuleSettingsError> {
        if !settings.is_object() {
            return Err(UpdateModuleSettingsError::InvalidSettings);
        }

        let prepared = match prepare_module_settings_write(
            db,
            registry,
            ModuleLifecycleSettingsCommand {
                tenant_id,
                module_slug: module_slug.to_owned(),
                settings,
                context,
                expected_revision,
                expected_enabled: None,
                expected_settings: None,
            },
        )
        .await?
        {
            StaticSettingsPreparation::Replay(state) => return Ok(state.into()),
            StaticSettingsPreparation::Write(prepared) => prepared,
        };

        let manifest = PlatformCompositionService::active_manifest(db)
            .await
            .map_err(|error| UpdateModuleSettingsError::Policy(error.to_string()))?;
        let co_requisites = ManifestManager::module_policy_corequisites(&manifest)?;
        let infrastructure =
            ControlPlaneInfrastructure::default().with_transactional_event_writer(events);
        let writer = ModuleControlPlane::with_infrastructure(db.clone(), infrastructure)
            .lifecycle(registry, manifest.settings.default_enabled)
            .with_corequisites(co_requisites);
        let settings =
            validate_shop_url_settings(db, tenant_id, module_slug, prepared.settings().clone())
                .await?;
        let setting_requirements = prepared
            .schema()
            .iter()
            .filter_map(|(key, spec)| {
                let required_modules =
                    crate::services::static_module_settings_admin::required_modules_for_setting(
                        module_slug,
                        key,
                    );
                (!required_modules.is_empty()).then_some(rustok_modules::StaticSettingRequirement {
                    key,
                    required_modules,
                    default_value: spec.default.as_ref(),
                })
            })
            .collect::<Vec<_>>();
        let settings = validate_forum_module_settings(module_slug, settings)?;
        #[cfg(feature = "mod-seo")]
        if module_slug == "seo" {
            rustok_seo::SeoSettingsService::decode_settings(settings.clone())
                .map_err(|error| UpdateModuleSettingsError::Validation(error.to_string()))?;
        }

        let state = writer
            .update_prepared_static_settings(&prepared, settings, &setting_requirements)
            .await
            .map_err(map_lifecycle_writer_settings_error)?;
        Ok(state.into())
    }
}

pub(crate) async fn prepare_module_settings_write(
    db: &DatabaseConnection,
    registry: &ModuleRegistry,
    command: ModuleLifecycleSettingsCommand,
) -> Result<StaticSettingsPreparation, UpdateModuleSettingsError> {
    let slug = command.module_slug.clone();
    ModuleLifecycleDbWriter::prepare_static_settings(db, command, || {
        if registry.get(&slug).is_none() {
            return Err(ModuleLifecycleDbWriterError::UnknownModule(slug.clone()));
        }
        registered_module_settings_schema(registry, &slug).map_err(|_| {
            ModuleLifecycleDbWriterError::OperationReceipt(PortError::unavailable(
                "modules.static_settings_schema_unavailable",
                "compiled module settings schema is unavailable",
            ))
        })
    })
    .await
    .map_err(map_lifecycle_writer_settings_error)
}

async fn validate_shop_url_settings(
    _db: &DatabaseConnection,
    _tenant_id: uuid::Uuid,
    _module_slug: &str,
    settings: serde_json::Value,
) -> Result<serde_json::Value, UpdateModuleSettingsError> {
    #[cfg(feature = "mod-commerce")]
    {
        use rustok_commerce::storefront_shop_routes::{
            SHOP_URLS_SETTING, normalize_shop_url_settings,
        };
        use rustok_tenant::{TenantLocalePolicyPort, TenantService};

        if _module_slug == "commerce"
            && settings
                .get(SHOP_URLS_SETTING)
                .and_then(serde_json::Value::as_object)
                .is_some_and(|urls| !urls.is_empty())
        {
            let context = rustok_api::PortContext::new(
                _tenant_id.to_string(),
                rustok_api::PortActor::service("rustok-server.shop-url-validation"),
                rustok_api::PLATFORM_FALLBACK_LOCALE,
                format!("shop-url-validation:{_tenant_id}"),
            )
            .with_deadline(std::time::Duration::from_secs(2));
            let policy = TenantService::new(_db.clone())
                .read_locale_policy(context)
                .await
                .map_err(|_| {
                    UpdateModuleSettingsError::Policy("Site languages are unavailable".to_owned())
                })?;
            let locales = policy
                .locales
                .into_iter()
                .map(|entry| entry.locale.into_inner())
                .collect::<Vec<_>>();
            let mut settings = settings;
            normalize_shop_url_settings(&mut settings, &locales)
                .map_err(UpdateModuleSettingsError::Validation)?;
            return Ok(settings);
        }
    }
    Ok(settings)
}

fn validate_forum_module_settings(
    module_slug: &str,
    settings: serde_json::Value,
) -> Result<serde_json::Value, UpdateModuleSettingsError> {
    if module_slug != "forum" {
        return Ok(settings);
    }
    #[cfg(feature = "mod-forum")]
    {
        let parsed: rustok_forum::ForumModuleSettings = serde_json::from_value(settings.clone())
            .map_err(|_| UpdateModuleSettingsError::InvalidSettings)?;
        parsed
            .validate()
            .map_err(|error| UpdateModuleSettingsError::Validation(error.to_string()))?;
    }
    Ok(settings)
}

fn map_toggle_validation_error(error: ModuleToggleValidationError) -> ToggleModuleError {
    match error {
        ModuleToggleValidationError::TenantGrantDenied => ToggleModuleError::TenantGrantDenied,
        ModuleToggleValidationError::InvalidModuleSlug(module_slug) => {
            ToggleModuleError::InvalidModuleSlug(module_slug)
        }
        ModuleToggleValidationError::UnknownModule => ToggleModuleError::UnknownModule,
        ModuleToggleValidationError::CoreModuleCannotBeDisabled(module_slug) => {
            ToggleModuleError::CoreModuleCannotBeDisabled(module_slug)
        }
        ModuleToggleValidationError::MissingDependencies(dependencies) => {
            ToggleModuleError::MissingDependencies(dependencies.join(", "))
        }
        ModuleToggleValidationError::IncompatibleDependencies(dependencies) => {
            ToggleModuleError::IncompatibleDependencies(dependencies.join(", "))
        }
        ModuleToggleValidationError::HasDependents(dependents) => {
            ToggleModuleError::HasDependents(dependents.join(", "))
        }
    }
}

fn map_toggle_execution_error(error: ModuleLifecycleExecutionError) -> ToggleModuleError {
    match error {
        ModuleLifecycleExecutionError::Validation(error) => map_toggle_validation_error(error),
        ModuleLifecycleExecutionError::Persistence(error) => {
            ToggleModuleError::Database(DbErr::Custom(error))
        }
        ModuleLifecycleExecutionError::PreHook(error) => ToggleModuleError::PreHookFailed(error),
        ModuleLifecycleExecutionError::SettingsMigrationRequired {
            module_slug,
            reason,
        } => ToggleModuleError::SettingsMigrationRequired {
            module_slug,
            reason,
        },
        ModuleLifecycleExecutionError::SettingsSchemaUnavailable(error) => {
            ToggleModuleError::SettingsSchemaUnavailable(error)
        }
        ModuleLifecycleExecutionError::PostHook(error) => ToggleModuleError::PostHookFailed(error),
        ModuleLifecycleExecutionError::InvalidCommandIdentity => {
            ToggleModuleError::InvalidCommandIdentity
        }
        ModuleLifecycleExecutionError::InvalidCommandContext(_) => {
            ToggleModuleError::InvalidCommandContext
        }
        ModuleLifecycleExecutionError::IdempotencyConflict => {
            ToggleModuleError::IdempotencyConflict
        }
        ModuleLifecycleExecutionError::RevisionConflict {
            expected, current, ..
        } => ToggleModuleError::RevisionConflict { expected, current },
        ModuleLifecycleExecutionError::OperationInProgress { .. } => {
            ToggleModuleError::OperationInProgress
        }
        ModuleLifecycleExecutionError::OperationOrphaned { operation_id, .. } => {
            ToggleModuleError::OperationOrphaned { operation_id }
        }
        ModuleLifecycleExecutionError::ClaimLost { .. } => ToggleModuleError::ClaimLost,
        ModuleLifecycleExecutionError::PolicyTransition(error) => ToggleModuleError::Policy(error),
    }
}

fn map_lifecycle_writer_error(error: ModuleLifecycleDbWriterError) -> ToggleModuleError {
    match error {
        ModuleLifecycleDbWriterError::Lifecycle(error) => map_toggle_execution_error(error),
        ModuleLifecycleDbWriterError::Database(error) => {
            ToggleModuleError::Database(DbErr::Custom(error))
        }
        ModuleLifecycleDbWriterError::Configuration(error) => ToggleModuleError::Policy(error),
        ModuleLifecycleDbWriterError::Definition(error) => {
            ToggleModuleError::Policy(error.to_string())
        }
        ModuleLifecycleDbWriterError::Policy(error) => ToggleModuleError::Policy(error.to_string()),
        ModuleLifecycleDbWriterError::Recovery(error) => {
            ToggleModuleError::Policy(error.to_string())
        }
        ModuleLifecycleDbWriterError::UnknownModule(_) => ToggleModuleError::UnknownModule,
        ModuleLifecycleDbWriterError::ArtifactSettings {
            module_slug,
            reason,
        } => ToggleModuleError::Policy(format!("artifact settings for `{module_slug}`: {reason}")),
        ModuleLifecycleDbWriterError::Settings(error) => {
            ToggleModuleError::Policy(error.to_string())
        }
        ModuleLifecycleDbWriterError::SettingsSnapshotConflict => ToggleModuleError::Policy(
            "module settings changed since the reviewed snapshot".to_string(),
        ),
        ModuleLifecycleDbWriterError::InvalidSettingsCommand(error) => {
            ToggleModuleError::Policy(error)
        }
        ModuleLifecycleDbWriterError::PolicyTransition(error) => ToggleModuleError::Policy(error),
        ModuleLifecycleDbWriterError::OperationReceipt(error) => {
            ToggleModuleError::Policy(error.to_string())
        }
        error @ ModuleLifecycleDbWriterError::InvalidTenantOverrideQuery => {
            ToggleModuleError::Policy(error.to_string())
        }
        error @ ModuleLifecycleDbWriterError::Security(_) => {
            ToggleModuleError::Policy(error.to_string())
        }
    }
}

fn map_lifecycle_writer_recovery_error(
    error: ModuleLifecycleDbWriterError,
) -> ModuleOperationRecoveryError {
    match error {
        ModuleLifecycleDbWriterError::Recovery(error) => map_module_recovery_error(error),
        ModuleLifecycleDbWriterError::Lifecycle(
            ModuleLifecycleExecutionError::InvalidCommandIdentity,
        ) => ModuleOperationRecoveryError::InvalidCommandIdentity,
        ModuleLifecycleDbWriterError::Lifecycle(
            ModuleLifecycleExecutionError::InvalidCommandContext(_),
        ) => ModuleOperationRecoveryError::InvalidCommandContext,
        ModuleLifecycleDbWriterError::Lifecycle(
            ModuleLifecycleExecutionError::IdempotencyConflict,
        ) => ModuleOperationRecoveryError::IdempotencyConflict,
        ModuleLifecycleDbWriterError::Lifecycle(
            ModuleLifecycleExecutionError::RevisionConflict {
                expected, current, ..
            },
        ) => ModuleOperationRecoveryError::RevisionConflict { expected, current },
        ModuleLifecycleDbWriterError::Lifecycle(
            ModuleLifecycleExecutionError::OperationInProgress { .. },
        ) => ModuleOperationRecoveryError::OperationInProgress,
        ModuleLifecycleDbWriterError::Lifecycle(
            error @ ModuleLifecycleExecutionError::SettingsMigrationRequired { .. },
        ) => ModuleOperationRecoveryError::Toggle(map_toggle_execution_error(error)),
        ModuleLifecycleDbWriterError::Lifecycle(error) => {
            ModuleOperationRecoveryError::Toggle(map_toggle_execution_error(error))
        }
        ModuleLifecycleDbWriterError::Database(error) => {
            ModuleOperationRecoveryError::Database(DbErr::Custom(error))
        }
        ModuleLifecycleDbWriterError::Configuration(error) => {
            ModuleOperationRecoveryError::Policy(error)
        }
        ModuleLifecycleDbWriterError::Definition(error) => {
            ModuleOperationRecoveryError::Policy(error.to_string())
        }
        ModuleLifecycleDbWriterError::Policy(error) => {
            ModuleOperationRecoveryError::Policy(error.to_string())
        }
        ModuleLifecycleDbWriterError::UnknownModule(error) => {
            ModuleOperationRecoveryError::Policy(error)
        }
        ModuleLifecycleDbWriterError::ArtifactSettings {
            module_slug,
            reason,
        } => ModuleOperationRecoveryError::Policy(format!(
            "artifact settings for `{module_slug}`: {reason}"
        )),
        ModuleLifecycleDbWriterError::Settings(error) => {
            ModuleOperationRecoveryError::Database(DbErr::Custom(error.to_string()))
        }
        ModuleLifecycleDbWriterError::SettingsSnapshotConflict => {
            ModuleOperationRecoveryError::Policy(
                "module settings changed since the reviewed snapshot".to_string(),
            )
        }
        ModuleLifecycleDbWriterError::InvalidSettingsCommand(error) => {
            ModuleOperationRecoveryError::Policy(error)
        }
        ModuleLifecycleDbWriterError::PolicyTransition(error) => {
            ModuleOperationRecoveryError::Policy(error)
        }
        ModuleLifecycleDbWriterError::OperationReceipt(error) => {
            ModuleOperationRecoveryError::Policy(error.to_string())
        }
        error @ ModuleLifecycleDbWriterError::InvalidTenantOverrideQuery => {
            ModuleOperationRecoveryError::Policy(error.to_string())
        }
        error @ ModuleLifecycleDbWriterError::Security(_) => {
            ModuleOperationRecoveryError::Policy(error.to_string())
        }
    }
}

pub(crate) fn map_lifecycle_writer_settings_error(
    error: ModuleLifecycleDbWriterError,
) -> UpdateModuleSettingsError {
    match error {
        ModuleLifecycleDbWriterError::UnknownModule(_) => UpdateModuleSettingsError::UnknownModule,
        ModuleLifecycleDbWriterError::ArtifactSettings {
            module_slug,
            reason,
        } => UpdateModuleSettingsError::Validation(format!(
            "artifact settings for `{module_slug}`: {reason}"
        )),
        ModuleLifecycleDbWriterError::Settings(error) => map_module_settings_store_error(error),
        ModuleLifecycleDbWriterError::SettingsSnapshotConflict => {
            UpdateModuleSettingsError::SettingsSnapshotConflict
        }
        ModuleLifecycleDbWriterError::InvalidSettingsCommand(error) => {
            UpdateModuleSettingsError::Validation(error)
        }
        ModuleLifecycleDbWriterError::Database(error) => {
            UpdateModuleSettingsError::Database(DbErr::Custom(error))
        }
        ModuleLifecycleDbWriterError::Configuration(error) => {
            UpdateModuleSettingsError::Policy(error)
        }
        ModuleLifecycleDbWriterError::Definition(error) => {
            UpdateModuleSettingsError::Policy(error.to_string())
        }
        ModuleLifecycleDbWriterError::Policy(error) => {
            UpdateModuleSettingsError::Policy(error.to_string())
        }
        ModuleLifecycleDbWriterError::Lifecycle(
            ModuleLifecycleExecutionError::IdempotencyConflict,
        ) => UpdateModuleSettingsError::IdempotencyConflict,
        ModuleLifecycleDbWriterError::Lifecycle(
            ModuleLifecycleExecutionError::RevisionConflict {
                expected, current, ..
            },
        ) => UpdateModuleSettingsError::RevisionConflict { expected, current },
        ModuleLifecycleDbWriterError::Lifecycle(
            ModuleLifecycleExecutionError::OperationInProgress { .. },
        ) => UpdateModuleSettingsError::OperationInProgress,
        ModuleLifecycleDbWriterError::Lifecycle(error) => {
            UpdateModuleSettingsError::Policy(error.to_string())
        }
        ModuleLifecycleDbWriterError::Recovery(error) => {
            UpdateModuleSettingsError::Policy(error.to_string())
        }
        ModuleLifecycleDbWriterError::PolicyTransition(error) => {
            UpdateModuleSettingsError::Policy(error)
        }
        ModuleLifecycleDbWriterError::OperationReceipt(error) => {
            map_lifecycle_settings_receipt_error(error)
        }
        error @ ModuleLifecycleDbWriterError::InvalidTenantOverrideQuery => {
            UpdateModuleSettingsError::Policy(error.to_string())
        }
        error @ ModuleLifecycleDbWriterError::Security(_) => {
            UpdateModuleSettingsError::Policy(error.to_string())
        }
    }
}

pub(crate) fn map_lifecycle_settings_receipt_error(error: PortError) -> UpdateModuleSettingsError {
    match error.code.as_str() {
        "modules.static_settings_schema_unavailable" => {
            UpdateModuleSettingsError::SettingsSchemaUnavailable
        }
        "modules.static_settings_distribution_rollout_in_progress" => {
            UpdateModuleSettingsError::DistributionRolloutInProgress
        }
        "outbox.operation_receipt_conflict" => UpdateModuleSettingsError::IdempotencyConflict,
        "outbox.operation_receipt_in_progress"
        | "modules.static_lifecycle_operation_in_progress" => {
            UpdateModuleSettingsError::OperationInProgress
        }
        "modules.static_lifecycle_settings_snapshot_conflict" => {
            UpdateModuleSettingsError::SettingsSnapshotConflict
        }
        "modules.static_lifecycle_settings_module_disabled" => {
            UpdateModuleSettingsError::ModuleNotEnabledRecorded
        }
        "modules.static_lifecycle_settings_invalid" => {
            UpdateModuleSettingsError::Validation(error.message.clone())
        }
        "modules.static_lifecycle_revision_conflict" => {
            UpdateModuleSettingsError::RevisionConflictRecorded
        }
        _ => UpdateModuleSettingsError::Policy(error.to_string()),
    }
}

fn map_module_recovery_error(error: ModulesRecoveryError) -> ModuleOperationRecoveryError {
    match error {
        ModulesRecoveryError::OperationNotFound => ModuleOperationRecoveryError::OperationNotFound,
        ModulesRecoveryError::InvalidCommandIdentity => {
            ModuleOperationRecoveryError::InvalidCommandIdentity
        }
        ModulesRecoveryError::InvalidCommandContext(_) => {
            ModuleOperationRecoveryError::InvalidCommandContext
        }
        ModulesRecoveryError::NotRetryable(reason) => {
            ModuleOperationRecoveryError::NotRetryable(reason)
        }
        ModulesRecoveryError::StateMismatch {
            requested_override_enabled,
            current_override_enabled,
        } => ModuleOperationRecoveryError::StateMismatch {
            requested_enabled: override_state_label(requested_override_enabled).to_string(),
            current_enabled: override_state_label(current_override_enabled).to_string(),
        },
        ModulesRecoveryError::PostHookFailed(error) => {
            ModuleOperationRecoveryError::PostHookFailed(error)
        }
        ModulesRecoveryError::IdempotencyConflict => {
            ModuleOperationRecoveryError::IdempotencyConflict
        }
        ModulesRecoveryError::RevisionConflict { expected, current } => {
            ModuleOperationRecoveryError::RevisionConflict { expected, current }
        }
        ModulesRecoveryError::OperationInProgress => {
            ModuleOperationRecoveryError::OperationInProgress
        }
        ModulesRecoveryError::ClaimLost => ModuleOperationRecoveryError::ClaimLost,
        ModulesRecoveryError::Persistence(error) => {
            ModuleOperationRecoveryError::Database(DbErr::Custom(error))
        }
    }
}

fn override_state_label(value: Option<bool>) -> &'static str {
    match value {
        None => "inherit",
        Some(true) => "enabled",
        Some(false) => "disabled",
    }
}

fn map_module_settings_store_error(error: ModuleOperationStoreError) -> UpdateModuleSettingsError {
    match error {
        ModuleOperationStoreError::ModuleNotEnabled(module_slug) => {
            UpdateModuleSettingsError::ModuleNotEnabled(module_slug)
        }
        ModuleOperationStoreError::Database(error)
        | ModuleOperationStoreError::UniqueViolation(error) => {
            UpdateModuleSettingsError::Database(DbErr::Custom(error))
        }
        ModuleOperationStoreError::UnverifiableSqliteIdentity => {
            UpdateModuleSettingsError::Database(DbErr::Custom(
                "unverifiable SQLite tenant or module operation identity during settings persistence"
                    .to_string(),
            ))
        }
        ModuleOperationStoreError::OperationNotFound(_)
        | ModuleOperationStoreError::InvalidStatusTransition { .. } => {
            UpdateModuleSettingsError::Policy(
                "unexpected lifecycle operation transition error during settings persistence"
                    .to_string(),
            )
        }
        ModuleOperationStoreError::IdempotencyConflict
        | ModuleOperationStoreError::MissingIdempotencyKey => UpdateModuleSettingsError::Policy(
            "unexpected lifecycle idempotency error during settings persistence".to_string(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ModuleLifecycleService, UpdateModuleSettingsError, map_lifecycle_settings_receipt_error,
    };
    use crate::models::tenants;
    use crate::modules::{
        ManifestManager, ModulesManifest, build_registry, manifest::builtin_module_catalog,
    };
    use rustok_core::ModuleRegistry;
    use rustok_index::IndexModule;
    use rustok_migrations::SqliteTestMigrator as Migrator;
    use rustok_modules::{ModuleCommandContext, ModuleOperationStatus};
    use rustok_rbac::RbacModule;
    use rustok_tenant::TenantModule;
    use rustok_tenant::entities::tenant_module;
    use rustok_test_utils::db::setup_test_db_with_migrations;
    use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter};
    use serial_test::serial;
    use tempfile::tempdir;
    use uuid::Uuid;

    fn test_context(
        tenant_id: Uuid,
        actor_id: Uuid,
        idempotency_key: Uuid,
    ) -> ModuleCommandContext {
        ModuleCommandContext {
            actor_id,
            tenant_id: Some(tenant_id),
            trace_id: format!("test:static-lifecycle:{idempotency_key}"),
            correlation_id: idempotency_key,
            idempotency_key,
        }
    }

    #[test]
    fn module_operation_status_roundtrip() {
        for status in [
            ModuleOperationStatus::Validated,
            ModuleOperationStatus::Running,
            ModuleOperationStatus::CommittedHookPending,
            ModuleOperationStatus::Committed,
            ModuleOperationStatus::Failed,
        ] {
            let encoded = status.to_string();
            assert_eq!(ModuleOperationStatus::parse(&encoded), Some(status));
        }
        assert_eq!(ModuleOperationStatus::parse("unknown"), None);
        assert_eq!(
            "validated".parse::<ModuleOperationStatus>(),
            Ok(ModuleOperationStatus::Validated)
        );
        assert_eq!(
            "running".parse::<ModuleOperationStatus>(),
            Ok(ModuleOperationStatus::Running)
        );
        assert_eq!(
            "committed".parse::<ModuleOperationStatus>(),
            Ok(ModuleOperationStatus::Committed)
        );
        assert_eq!(
            "failed".parse::<ModuleOperationStatus>(),
            Ok(ModuleOperationStatus::Failed)
        );
        assert_eq!("unknown".parse::<ModuleOperationStatus>(), Err(()));
        assert_eq!(String::from(ModuleOperationStatus::Validated), "validated");
        assert_eq!(String::from(ModuleOperationStatus::Running), "running");
        assert!(!ModuleOperationStatus::Validated.is_terminal());
        assert!(!ModuleOperationStatus::Running.is_terminal());
        assert!(!ModuleOperationStatus::CommittedHookPending.is_terminal());
        assert!(ModuleOperationStatus::CommittedHookPending.state_committed());
        assert!(ModuleOperationStatus::Committed.is_terminal());
        assert!(ModuleOperationStatus::Failed.is_terminal());
    }

    #[test]
    fn shared_settings_receipt_errors_preserve_retry_taxonomy() {
        assert!(matches!(
            map_lifecycle_settings_receipt_error(rustok_api::PortError::conflict(
                "outbox.operation_receipt_conflict",
                "conflicting command",
            )),
            UpdateModuleSettingsError::IdempotencyConflict
        ));
        assert!(matches!(
            map_lifecycle_settings_receipt_error(rustok_api::PortError::unavailable(
                "outbox.operation_receipt_in_progress",
                "operation in progress",
            )),
            UpdateModuleSettingsError::OperationInProgress
        ));
        assert!(matches!(
            map_lifecycle_settings_receipt_error(rustok_api::PortError::conflict(
                "modules.static_lifecycle_operation_in_progress",
                "operation in progress",
            )),
            UpdateModuleSettingsError::OperationInProgress
        ));
        assert!(matches!(
            map_lifecycle_settings_receipt_error(rustok_api::PortError::conflict(
                "modules.static_lifecycle_settings_snapshot_conflict",
                "reviewed snapshot is stale",
            )),
            UpdateModuleSettingsError::SettingsSnapshotConflict
        ));
        assert!(matches!(
            map_lifecycle_settings_receipt_error(rustok_api::PortError::validation(
                "modules.static_lifecycle_settings_module_disabled",
                "module is disabled",
            )),
            UpdateModuleSettingsError::ModuleNotEnabledRecorded
        ));
        assert!(matches!(
            map_lifecycle_settings_receipt_error(rustok_api::PortError::conflict(
                "modules.static_lifecycle_revision_conflict",
                "revision is stale",
            )),
            UpdateModuleSettingsError::RevisionConflictRecorded
        ));
    }

    struct OptionalSettingsModule;

    impl rustok_core::MigrationSource for OptionalSettingsModule {
        fn migrations(&self) -> Vec<Box<dyn sea_orm_migration::MigrationTrait>> {
            vec![]
        }
    }

    #[async_trait::async_trait]
    impl rustok_core::RusToKModule for OptionalSettingsModule {
        fn slug(&self) -> &'static str {
            "content"
        }

        fn name(&self) -> &'static str {
            "settings-test-content"
        }

        fn description(&self) -> &'static str {
            "optional module used by settings lifecycle tests"
        }

        fn version(&self) -> &'static str {
            "0.1.0"
        }
    }

    const CONTENT_PACKAGE: &str = r#"[module]
slug = "content"
version = "0.1.0"

[settings]
posts_per_page = { type = "integer", min = 1, max = 100 }
"#;

    fn build_settings_registry(package: &'static str) -> ModuleRegistry {
        build_test_registry().register_package(OptionalSettingsModule, package)
    }

    fn settings_manifest(root: &std::path::Path) -> std::path::PathBuf {
        // Bootstrap validates the compiled registry, even when a reduced build
        // uses a synthetic content module for the lifecycle operation itself.
        let mut catalog = builtin_module_catalog();
        let modules = build_registry()
            .list()
            .into_iter()
            .map(|module| {
                let slug = module.slug();
                (
                    slug.to_string(),
                    catalog.remove(slug).expect("compiled module declaration"),
                )
            })
            .collect();
        let manifest = ModulesManifest {
            schema: 2,
            app: "rustok-server".to_string(),
            modules,
            ..Default::default()
        };
        let path = root.join("modules.toml");
        ManifestManager::save_to_path(&path, &manifest).expect("save manifest");
        path
    }

    fn set_manifest_env(path: &std::path::Path) -> Option<String> {
        let previous = std::env::var("RUSTOK_MODULES_MANIFEST").ok();
        unsafe {
            std::env::set_var("RUSTOK_MODULES_MANIFEST", path);
        }
        previous
    }

    fn restore_manifest_env(previous: Option<String>) {
        match previous {
            Some(value) => unsafe {
                std::env::set_var("RUSTOK_MODULES_MANIFEST", value);
            },
            None => unsafe {
                std::env::remove_var("RUSTOK_MODULES_MANIFEST");
            },
        }
    }

    fn build_test_registry() -> ModuleRegistry {
        ModuleRegistry::new()
            .register(IndexModule)
            .register(TenantModule)
            .register(RbacModule)
    }

    #[test]
    fn disable_core_module_is_rejected() {
        let registry = build_test_registry();
        assert!(registry.is_core("tenant"));
        assert!(registry.is_core("rbac"));
        assert!(registry.is_core("index"));
    }

    #[test]
    fn disable_optional_module_is_allowed() {
        let registry = build_test_registry();
        assert!(!registry.is_core("content"));
        assert!(!registry.is_core("commerce"));
        assert!(!registry.is_core("blog"));
    }

    #[tokio::test]
    #[serial]
    async fn update_module_settings_persists_dormant_settings_for_disabled_optional_module() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let registry = build_settings_registry(CONTENT_PACKAGE);
        let tenant =
            tenants::ActiveModel::new("Module settings tenant", "module-settings-disabled")
                .insert(&db)
                .await
                .expect("insert tenant");
        let temp = tempdir().expect("tempdir");
        let package_dir = temp.path().join("crates/modules/rustok-content");
        std::fs::create_dir_all(&package_dir).expect("create content package directory");
        std::fs::write(
            package_dir.join("rustok-module.toml"),
            r#"[module]
slug = "content"
name = "Test"
version = "0.1.0"
ownership = "first_party"
trust_level = "verified"

[settings]
posts_per_page = { type = "integer", min = 1, max = 5 }
"#,
        )
        .expect("write workspace schema with a different bound");
        let manifest_path = settings_manifest(temp.path());
        let previous = set_manifest_env(&manifest_path);

        let result = ModuleLifecycleService::update_module_settings(
            &db,
            std::sync::Arc::new(rustok_outbox::OutboxTransport::new(db.clone())),
            &registry,
            tenant.id,
            "content",
            serde_json::json!({ "posts_per_page": 20 }),
            test_context(tenant.id, Uuid::new_v4(), Uuid::new_v4()),
            0,
        )
        .await;
        restore_manifest_env(previous);

        let snapshot = result.expect("dormant settings update succeeds");
        assert_eq!(snapshot.module_slug, "content");
        assert!(!snapshot.enabled);
        assert_eq!(
            snapshot.settings,
            serde_json::json!({ "posts_per_page": 20 })
        );
    }

    #[tokio::test]
    #[serial]
    async fn update_module_settings_persists_enabled_optional_module() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let registry = build_settings_registry(CONTENT_PACKAGE);
        let tenant = tenants::ActiveModel::new("Module settings tenant", "module-settings-enabled")
            .insert(&db)
            .await
            .expect("insert tenant");
        let temp = tempdir().expect("tempdir");
        let manifest_path = settings_manifest(temp.path());
        let previous = set_manifest_env(&manifest_path);

        ModuleLifecycleService::toggle_module(
            &db,
            std::sync::Arc::new(rustok_outbox::OutboxTransport::new(db.clone())),
            &registry,
            tenant.id,
            "content",
            true,
            test_context(tenant.id, Uuid::new_v4(), Uuid::new_v4()),
            0,
        )
        .await
        .expect("enable content module");

        let settings_actor = uuid::Uuid::new_v4();
        let settings_idempotency_key = uuid::Uuid::new_v4();
        let legacy = r#"{"posts_per_page":20.0}"#;
        let updated = ModuleLifecycleService::update_module_settings(
            &db,
            std::sync::Arc::new(rustok_outbox::OutboxTransport::new(db.clone())),
            &registry,
            tenant.id,
            "content",
            serde_json::from_str(legacy).unwrap(),
            test_context(tenant.id, settings_actor, settings_idempotency_key),
            1,
        )
        .await
        .expect("update module settings");
        let successor = build_settings_registry(
            r#"[module]
slug = "content"
version = "0.1.0"

[settings]
posts_per_page = { type = "integer", min = 1, max = 5 }
"#,
        );
        use sea_orm::ConnectionTrait;
        db.execute_unprepared(
            "UPDATE module_static_distribution_rollout_state SET revision = 1 WHERE state_id = 'current'",
        ).await.expect("fence writes while the serving head is unsettled");
        let replayed = ModuleLifecycleService::update_module_settings(
            &db,
            std::sync::Arc::new(rustok_outbox::OutboxTransport::new(db.clone())),
            &successor,
            tenant.id,
            "content",
            rustok_settings::parse_settings_json(legacy).unwrap(),
            test_context(tenant.id, settings_actor, settings_idempotency_key),
            1,
        )
        .await
        .expect("the original schema must replay its command during a rollout");
        let blocked = ModuleLifecycleService::update_module_settings(
            &db,
            std::sync::Arc::new(rustok_outbox::OutboxTransport::new(db.clone())),
            &successor,
            tenant.id,
            "content",
            serde_json::json!({ "posts_per_page": 4 }),
            test_context(tenant.id, Uuid::new_v4(), Uuid::new_v4()),
            updated.revision,
        )
        .await
        .expect_err("a new write must wait for rollout convergence");
        assert!(matches!(
            blocked,
            UpdateModuleSettingsError::DistributionRolloutInProgress
        ));
        db.execute_unprepared(
            "UPDATE module_static_distribution_rollout_state SET revision = 0 WHERE state_id = 'current'",
        ).await.expect("restore fixture head for the remaining revision assertions");
        let divergent_reuse = ModuleLifecycleService::update_module_settings(
            &db,
            std::sync::Arc::new(rustok_outbox::OutboxTransport::new(db.clone())),
            &registry,
            tenant.id,
            "content",
            serde_json::json!({ "posts_per_page": 30 }),
            test_context(tenant.id, settings_actor, settings_idempotency_key),
            1,
        )
        .await
        .expect_err("a reused settings key must bind the complete command");
        let stale_revision = ModuleLifecycleService::update_module_settings(
            &db,
            std::sync::Arc::new(rustok_outbox::OutboxTransport::new(db.clone())),
            &registry,
            tenant.id,
            "content",
            serde_json::json!({ "posts_per_page": 30 }),
            test_context(tenant.id, Uuid::new_v4(), Uuid::new_v4()),
            1,
        )
        .await
        .expect_err("settings must share the lifecycle aggregate revision");
        restore_manifest_env(previous);

        assert!(updated.enabled);
        assert_eq!(updated.settings["posts_per_page"], serde_json::json!(20.0));
        assert_eq!(updated.settings, replayed.settings);
        assert_eq!(updated.revision, 2);
        assert_eq!(replayed.revision, 2);
        assert!(matches!(
            divergent_reuse,
            UpdateModuleSettingsError::IdempotencyConflict
        ));
        assert!(matches!(
            stale_revision,
            UpdateModuleSettingsError::RevisionConflict {
                expected: 1,
                current: 2,
            }
        ));
    }

    #[tokio::test]
    #[serial]
    async fn update_module_settings_upserts_core_module_row() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let registry = ModuleRegistry::new()
            .register(IndexModule)
            .register(RbacModule)
            .register_package(
                TenantModule,
                r#"[module]
slug = "tenant"
version = "0.1.0"

[settings]
workspace_name = { type = "string" }
"#,
            );
        let tenant = tenants::ActiveModel::new("Module settings tenant", "module-settings-core")
            .insert(&db)
            .await
            .expect("insert tenant");
        let temp = tempdir().expect("tempdir");
        let manifest_path = settings_manifest(temp.path());
        let previous = set_manifest_env(&manifest_path);

        let updated = ModuleLifecycleService::update_module_settings(
            &db,
            std::sync::Arc::new(rustok_outbox::OutboxTransport::new(db.clone())),
            &registry,
            tenant.id,
            "tenant",
            serde_json::json!({ "workspace_name": "Acme" }),
            test_context(tenant.id, Uuid::new_v4(), Uuid::new_v4()),
            0,
        )
        .await
        .expect("update core module settings");
        restore_manifest_env(previous);

        assert!(updated.enabled);
        assert_eq!(updated.module_slug, "tenant");

        let stored = tenant_module::Entity::find()
            .filter(tenant_module::Column::TenantId.eq(tenant.id))
            .filter(tenant_module::Column::ModuleSlug.eq("tenant"))
            .one(&db)
            .await
            .expect("load stored core settings")
            .expect("tenant_modules row");
        assert_eq!(stored.settings["workspace_name"], serde_json::json!("Acme"));
        // A settings save records no enablement intent (tri-state): the
        // Core module stays available through the platform default, not
        // through a frozen flag.
        assert_eq!(stored.enabled, None);
    }

    #[tokio::test]
    #[serial]
    async fn update_module_settings_applies_schema_defaults() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let registry = build_settings_registry(
            r#"[module]
slug = "content"
version = "0.1.0"

[settings]
posts_per_page = { type = "integer", default = 20, min = 1, max = 100 }
show_summaries = { type = "boolean", default = true }
"#,
        );
        let tenant = tenants::ActiveModel::new("Module settings tenant", "module-settings-schema")
            .insert(&db)
            .await
            .expect("insert tenant");

        let temp = tempdir().expect("tempdir");
        let manifest_path = settings_manifest(temp.path());
        let previous = set_manifest_env(&manifest_path);

        ModuleLifecycleService::toggle_module(
            &db,
            std::sync::Arc::new(rustok_outbox::OutboxTransport::new(db.clone())),
            &registry,
            tenant.id,
            "content",
            true,
            test_context(tenant.id, Uuid::new_v4(), Uuid::new_v4()),
            0,
        )
        .await
        .expect("enable content module");

        let updated = ModuleLifecycleService::update_module_settings(
            &db,
            std::sync::Arc::new(rustok_outbox::OutboxTransport::new(db.clone())),
            &registry,
            tenant.id,
            "content",
            serde_json::json!({}),
            test_context(tenant.id, Uuid::new_v4(), Uuid::new_v4()),
            1,
        )
        .await
        .expect("update module settings");
        restore_manifest_env(previous);

        assert_eq!(updated.settings["posts_per_page"], serde_json::json!(20));
        assert_eq!(updated.settings["show_summaries"], serde_json::json!(true));
    }
}
