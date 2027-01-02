use async_trait::async_trait;
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::{Arc, OnceLock},
};
use thiserror::Error;
use uuid::Uuid;

use crate::backend::SupportedBackend;
use crate::policy::{
    ModuleEffectivePolicyCoRequisite, ModuleEffectivePolicyInstallationFact,
    ModuleEffectivePolicyMaintenanceInput, ModuleEffectivePolicyQuery,
    ModuleEffectivePolicyRuntimeInput,
};
use crate::policy_revision_consumer::{TenantModulePolicyInputs, load_tenant_policy_inputs};
use crate::recovery::{
    ModulePostHookRetryRequest, module_operation_recovery_plan, retry_failed_post_hook_operation,
};
use crate::{
    ArtifactInstallationResolveError, ArtifactLifecycleExecutor, ArtifactSandboxPolicyResolveError,
    ArtifactSandboxPolicyResolver, ControlPlaneInfrastructure, ModuleArtifactSecurityError,
    ModuleCommandContext, ModuleDefinitionCatalog, ModuleDefinitionError, ModuleDefinitionKind,
    ModuleDefinitionSource, ModuleEffectivePolicy, ModuleEffectivePolicyError,
    ModuleEffectivePolicyTransitionCoordinator, ModuleExecutionDispatcher,
    ModuleLifecycleExecutionError, ModuleLifecycleToggleRequest, ModuleOperationIssue,
    ModuleOperationJournal, ModuleOperationRecoveryError, ModuleOperationRecoveryPlan,
    ModuleOperationRequest, ModuleOperationStoreError, ModulePolicyRevisionConsumerError,
    ModulePolicyRevisionTransition, SeaOrmArtifactInstallationStore,
    SeaOrmArtifactSandboxPolicyResolver, SeaOrmModuleArtifactSecurityResolver,
    SeaOrmModulePolicyRevisionConsumer, StaticTenantLifecycleSnapshot, StaticTenantLifecycleStore,
    StaticTenantLifecycleStoreError, TenantModuleOverride, TenantModuleSettingsRecord,
    TenantModuleSettingsRequest, TenantModuleStateStore,
    artifact_schema::ArtifactSchemaValidatorCache,
    artifact_settings::{self, ArtifactSettingsStoreError},
    execute_module_toggle,
};
use futures_util::future::BoxFuture;
use rustok_api::{
    ModuleEffectivePolicyDecisionView, PortError, StaticModuleSettingsReader,
    StaticTenantModuleView, is_valid_module_slug,
};
use rustok_core::ModuleRegistry;
use rustok_outbox_storage::idempotency::{self, Admission};

/// Upper bound for one tenant's module override rows. The catalog itself is
/// far smaller; more persisted rows than this indicate corrupted state and
/// fail closed instead of loading unbounded input into policy resolution.
pub(crate) const MAX_TENANT_MODULE_OVERRIDES: u32 = 1_000;

/// Bounded retries for deriving one lifecycle policy transition. A retry is
/// required only when another tenant lifecycle command advances the shared
/// policy cursor while this command is deriving its full snapshot; the bound
/// turns pathological contention into a typed conflict instead of an
/// unbounded derivation loop.
const MAX_POLICY_EXECUTION_CONTEXT_ATTEMPTS: usize = 3;

/// Database-backed adapter for module lifecycle execution in a host composition.
///
/// The caller supplies the selected distribution registry and its declared
/// defaults; this adapter owns the durable override read and lifecycle write.
pub struct ModuleLifecycleDbWriter<'a> {
    db: DatabaseConnection,
    infrastructure: ControlPlaneInfrastructure,
    catalog: Option<Arc<ModuleDefinitionCatalog>>,
    /// Catalog built from the static registry on first use. The registry is
    /// fixed for the process lifetime, so the catalog never changes and is
    /// shared instead of rebuilt (and deep-cloned) per call.
    registry_catalog: OnceLock<Arc<ModuleDefinitionCatalog>>,
    static_registry: Option<&'a ModuleRegistry>,
    artifact_executor: Option<&'a dyn ArtifactLifecycleExecutor>,
    default_enabled_modules: Vec<String>,
    co_requisites: Vec<ModuleEffectivePolicyCoRequisite>,
    settings_schema_validators: ArtifactSchemaValidatorCache,
    static_settings_schema: Option<(
        String,
        Result<
            HashMap<String, rustok_settings::ModuleSettingSpec>,
            crate::executor::StaticSettingsSchemaResolutionError,
        >,
    )>,
}

/// Host-declared prerequisites for changing a static module setting.
pub struct StaticSettingRequirement<'a> {
    pub key: &'a str,
    pub required_modules: &'a [&'a str],
    pub default_value: Option<&'a serde_json::Value>,
}

/// Owner-owned view of one explicit tenant module override. Effective
/// availability remains a separate `ModuleEffectivePolicy` decision.
#[derive(Clone, Debug, PartialEq)]
pub struct TenantModuleOverrideSnapshot {
    pub module_slug: String,
    /// Recorded tenant enablement intent, or `None` when the row carries
    /// settings without intent (the platform default applies).
    pub enabled: Option<bool>,
    pub settings: serde_json::Value,
}

enum TenantOverrideSelection<'a> {
    All,
    Exact(&'a str),
    StaticSlugs(&'a [&'a str]),
}

/// Host-composed read boundary for static tenant lifecycle projections.
///
/// The host supplies active-composition inputs through one implementation of
/// this port. Native transports must not deserialize the manifest or rebuild
/// lifecycle revisions from override rows.
#[async_trait]
pub trait StaticModuleLifecycleReader: Send + Sync {
    async fn static_tenant_module_views(
        &self,
        tenant_id: Uuid,
        limit: u32,
    ) -> Result<Vec<StaticTenantModuleView>, StaticModuleLifecycleReaderError>;

    async fn static_lifecycle_revisions(
        &self,
        tenant_id: Uuid,
        module_slugs: Vec<String>,
    ) -> Result<BTreeMap<String, i64>, StaticModuleLifecycleReaderError>;
}

/// Stable host-port failure for unavailable static lifecycle projections.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum StaticModuleLifecycleReaderError {
    #[error("static module lifecycle projection is unavailable")]
    Unavailable,
}

/// A host-composed static lifecycle reader shared with internal transports.
#[derive(Clone)]
pub struct SharedStaticModuleLifecycleReader(pub Arc<dyn StaticModuleLifecycleReader>);

/// Authenticated, replayable command for one platform-native tenant lifecycle
/// transition. Hosts derive the complete tenant-matched context from the
/// authenticated request; callers never supply separate actor, trace,
/// correlation, or idempotency values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleLifecycleToggleCommand {
    pub tenant_id: Uuid,
    pub module_slug: String,
    pub enabled: bool,
    pub context: ModuleCommandContext,
    pub expected_revision: u64,
}

/// Authenticated, replayable command for a post-hook retry or compensation.
/// Hosts derive the tenant-matched command context; the owner binds its
/// persisted audit evidence to that context and never accepts caller-provided
/// display text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleLifecycleRecoveryCommand {
    pub tenant_id: Uuid,
    pub operation_id: Uuid,
    pub context: ModuleCommandContext,
    pub expected_revision: u64,
}

/// Authenticated static-module settings command. The normalized settings and
/// every concurrency identity participate in its durable receipt fingerprint.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModuleLifecycleSettingsCommand {
    pub tenant_id: Uuid,
    pub module_slug: String,
    pub settings: serde_json::Value,
    pub context: ModuleCommandContext,
    pub expected_revision: u64,
    /// Reviewed automation supplies the exact prior snapshot: the prior
    /// recorded enablement intent with the platform default applied and the
    /// prior settings object. This is not the full effective policy decision.
    /// Both must be supplied together or not at all. The ordinary editor
    /// leaves both values absent and relies on the aggregate revision.
    pub expected_enabled: Option<bool>,
    pub expected_settings: Option<serde_json::Value>,
}

/// Immutable response retained in the owner-operation receipt ledger.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModuleLifecycleSettingsResult {
    pub module_slug: String,
    pub enabled: bool,
    pub settings: serde_json::Value,
    pub revision: u64,
}

/// Assignment is owned by Modules. Acting tenant identifies the Root principal,
/// while context.tenant_id identifies the target of the module operation.
#[derive(Clone, Debug)]
pub struct NativeModuleGrantCommand {
    pub acting_tenant_id: Uuid,
    pub module_slug: String,
    pub allowed: bool,
    pub expected_revision: u64,
    pub context: ModuleCommandContext,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeModuleGrant {
    pub module_slug: String,
    pub allowed: bool,
    pub revision: u64,
}

/// An optional native module's retained intent and current availability for one tenant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeModuleAssignment {
    pub grant: NativeModuleGrant,
    pub tenant_enabled: Option<bool>,
    pub default_enabled: bool,
    pub effective: ModuleEffectivePolicyDecisionView,
}

#[derive(Serialize)]
struct ModuleLifecycleSettingsReceiptRequest<'a> {
    // Actor is the replay-principal boundary; trace/correlation are not.
    actor_id: Uuid,
    expected_revision: u64,
    module_slug: &'a str,
    settings: &'a serde_json::Value,
    expected_enabled: Option<bool>,
    expected_settings: Option<&'a serde_json::Value>,
}

const STATIC_LIFECYCLE_OWNER_SLUG: &str = "modules.static_lifecycle";
const STATIC_LIFECYCLE_SETTINGS_OPERATION: &str = "settings";

/// Historical replay is resolved before the host runs current domain validation.
pub enum StaticSettingsPreparation {
    Replay(ModuleLifecycleSettingsResult),
    Write(Box<PreparedStaticSettings>),
}

pub struct PreparedStaticSettings {
    command: ModuleLifecycleSettingsCommand,
    schema: crate::static_settings_schema_archive::ArchivedSchema,
    rollout_revision: u64,
}

impl PreparedStaticSettings {
    pub fn settings(&self) -> &serde_json::Value {
        &self.command.settings
    }

    pub fn schema(&self) -> &std::collections::HashMap<String, rustok_settings::ModuleSettingSpec> {
        &self.schema.schema
    }
}

impl<'a> From<&'a ModuleLifecycleSettingsCommand> for ModuleLifecycleSettingsReceiptRequest<'a> {
    fn from(command: &'a ModuleLifecycleSettingsCommand) -> Self {
        Self {
            actor_id: command.context.actor_id,
            expected_revision: command.expected_revision,
            module_slug: &command.module_slug,
            settings: &command.settings,
            expected_enabled: command.expected_enabled,
            expected_settings: command.expected_settings.as_ref(),
        }
    }
}

struct OverrideOperationRequest<'a> {
    tenant_id: Uuid,
    module_slug: &'a str,
    enabled: bool,
    requested_override_enabled: Option<bool>,
    context: &'a ModuleCommandContext,
    expected_revision: u64,
    recovery_source_id: Option<Uuid>,
}

impl<'a> ModuleLifecycleDbWriter<'a> {
    pub fn new(
        db: DatabaseConnection,
        registry: &'a ModuleRegistry,
        default_enabled_modules: Vec<String>,
    ) -> Self {
        let infrastructure = ControlPlaneInfrastructure::for_database(db.clone());
        Self::with_infrastructure(db, registry, default_enabled_modules, infrastructure)
    }

    pub fn with_infrastructure(
        db: DatabaseConnection,
        registry: &'a ModuleRegistry,
        default_enabled_modules: Vec<String>,
        infrastructure: ControlPlaneInfrastructure,
    ) -> Self {
        Self {
            db,
            infrastructure,
            catalog: None,
            registry_catalog: OnceLock::new(),
            static_registry: Some(registry),
            artifact_executor: None,
            default_enabled_modules,
            co_requisites: Vec::new(),
            settings_schema_validators: ArtifactSchemaValidatorCache::default(),
            static_settings_schema: None,
        }
    }

    /// Creates the lifecycle owner for a verified native distribution. The
    /// supplied catalog carries the exact promoted release identities while
    /// the compiled registry remains the only implementation handle source.
    pub fn static_distribution_with_infrastructure(
        db: DatabaseConnection,
        catalog: ModuleDefinitionCatalog,
        registry: &'a ModuleRegistry,
        default_enabled_modules: Vec<String>,
        infrastructure: ControlPlaneInfrastructure,
    ) -> Self {
        Self {
            db,
            infrastructure,
            catalog: Some(Arc::new(catalog)),
            registry_catalog: OnceLock::new(),
            static_registry: Some(registry),
            artifact_executor: None,
            default_enabled_modules,
            co_requisites: Vec::new(),
            settings_schema_validators: ArtifactSchemaValidatorCache::default(),
            static_settings_schema: None,
        }
    }

    /// Creates a lifecycle writer for an artifact-only composition. It has no
    /// compiled registry fallback: hooks dispatch through the admitted runtime
    /// executor supplied by the host composition.
    pub fn artifact_only(
        db: DatabaseConnection,
        catalog: ModuleDefinitionCatalog,
        artifact_executor: &'a dyn ArtifactLifecycleExecutor,
        default_enabled_modules: Vec<String>,
    ) -> Self {
        Self::artifact_only_with_infrastructure(
            db,
            catalog,
            artifact_executor,
            default_enabled_modules,
            ControlPlaneInfrastructure::default(),
        )
    }

    pub fn artifact_only_with_infrastructure(
        db: DatabaseConnection,
        catalog: ModuleDefinitionCatalog,
        artifact_executor: &'a dyn ArtifactLifecycleExecutor,
        default_enabled_modules: Vec<String>,
        infrastructure: ControlPlaneInfrastructure,
    ) -> Self {
        Self {
            db,
            infrastructure,
            catalog: Some(Arc::new(catalog)),
            registry_catalog: OnceLock::new(),
            static_registry: None,
            artifact_executor: Some(artifact_executor),
            default_enabled_modules,
            co_requisites: Vec::new(),
            settings_schema_validators: ArtifactSchemaValidatorCache::default(),
            static_settings_schema: None,
        }
    }

    /// Adds deployment-admitted availability constraints to every effective
    /// policy resolved by this lifecycle owner. The host-facing shape is only
    /// a normalized selection map; the owner converts it to its typed policy
    /// input without creating dependency or migration-order edges.
    pub fn with_corequisites(
        mut self,
        co_requisites: BTreeMap<String, BTreeMap<String, String>>,
    ) -> Self {
        self.co_requisites = co_requisites
            .into_iter()
            .flat_map(|(module_slug, required_modules)| {
                required_modules.into_iter().map(
                    move |(required_module_slug, version_requirement)| {
                        ModuleEffectivePolicyCoRequisite {
                            module_slug: module_slug.clone(),
                            required_module_slug,
                            version_requirement,
                        }
                    },
                )
            })
            .collect();
        self
    }

    /// Supplies the host-resolved active static schema for lifecycle preflight.
    /// The owner reads and validates retained settings after acquiring its claim.
    pub fn with_static_settings_schema(
        self,
        module_slug: String,
        schema: HashMap<String, rustok_settings::ModuleSettingSpec>,
    ) -> Self {
        self.with_static_settings_schema_result(
            module_slug,
            Ok::<_, crate::executor::StaticSettingsSchemaResolutionError>(schema),
        )
    }

    /// Preserve a schema resolution failure until the owner has checked
    /// whether this exact lifecycle command has already completed.
    pub fn with_static_settings_schema_result(
        mut self,
        module_slug: String,
        schema: Result<
            HashMap<String, rustok_settings::ModuleSettingSpec>,
            impl Into<crate::executor::StaticSettingsSchemaResolutionError>,
        >,
    ) -> Self {
        self.static_settings_schema = Some((module_slug, schema.map_err(Into::into)));
        self
    }

    pub async fn toggle(
        &self,
        command: ModuleLifecycleToggleCommand,
    ) -> Result<crate::ModuleLifecycleToggleResult, ModuleLifecycleDbWriterError> {
        if command.tenant_id.is_nil()
            || command.context.tenant_id != Some(command.tenant_id)
            || !is_valid_module_slug(&command.module_slug)
        {
            return Err(ModuleLifecycleDbWriterError::Lifecycle(
                ModuleLifecycleExecutionError::InvalidCommandIdentity,
            ));
        }
        command.context.validate().map_err(|error| {
            ModuleLifecycleDbWriterError::Lifecycle(
                ModuleLifecycleExecutionError::InvalidCommandContext(error),
            )
        })?;
        self.apply_override_with_operation_context(OverrideOperationRequest {
            tenant_id: command.tenant_id,
            module_slug: &command.module_slug,
            enabled: command.enabled,
            requested_override_enabled: Some(command.enabled),
            context: &command.context,
            expected_revision: command.expected_revision,
            recovery_source_id: None,
        })
        .await
    }

    /// Recovers the original CAS precondition for an exact replay without
    /// treating current aggregate state as the identity of the old command.
    /// A missing journal entry returns `None`; callers must still handle a
    /// concurrent first admission and must never infer a legacy missing revision.
    pub async fn original_toggle_revision(
        &self,
        tenant_id: Uuid,
        module_slug: &str,
        enabled: bool,
        context: &ModuleCommandContext,
    ) -> Result<Option<u64>, ModuleLifecycleDbWriterError> {
        if tenant_id.is_nil()
            || context.tenant_id != Some(tenant_id)
            || !is_valid_module_slug(module_slug)
        {
            return Err(ModuleLifecycleDbWriterError::Lifecycle(
                ModuleLifecycleExecutionError::InvalidCommandIdentity,
            ));
        }
        context.validate().map_err(|error| {
            ModuleLifecycleDbWriterError::Lifecycle(
                ModuleLifecycleExecutionError::InvalidCommandContext(error),
            )
        })?;
        let operation = ModuleOperationJournal::find_by_idempotency_key(
            &self.db,
            tenant_id,
            context.idempotency_key,
        )
        .await
        .map_err(map_idempotency_command_error)?;
        let Some(operation) = operation else {
            return Ok(None);
        };
        if operation.module_slug != module_slug
            || operation.requested_enabled != enabled
            || operation.recovery_source_id.is_some()
            || operation.requested_by.as_deref() != Some(context.actor_id.to_string().as_str())
        {
            return Err(ModuleLifecycleDbWriterError::Lifecycle(
                ModuleLifecycleExecutionError::IdempotencyConflict,
            ));
        }
        operation.expected_revision.map(Some).ok_or_else(|| {
            ModuleLifecycleDbWriterError::Lifecycle(ModuleLifecycleExecutionError::Persistence(
                "original lifecycle revision is unavailable for replay".to_string(),
            ))
        })
    }

    async fn apply_override_with_operation_context(
        &self,
        request: OverrideOperationRequest<'_>,
    ) -> Result<crate::ModuleLifecycleToggleResult, ModuleLifecycleDbWriterError> {
        let (
            catalog,
            effective_enabled_modules,
            ordering_enabled_modules,
            previous_override_enabled,
            current_settings,
            policy_transition,
        ) = self
            .override_execution_context(
                request.tenant_id,
                request.module_slug,
                request.requested_override_enabled,
            )
            .await?;
        let dispatcher = match (self.static_registry, self.artifact_executor) {
            (Some(registry), Some(executor)) => {
                ModuleExecutionDispatcher::new(&catalog, registry).with_artifact_executor(executor)
            }
            (Some(registry), None) => ModuleExecutionDispatcher::new(&catalog, registry),
            (None, Some(executor)) => ModuleExecutionDispatcher::artifact_only(&catalog, executor),
            (None, None) => {
                return Err(ModuleLifecycleDbWriterError::Configuration(
                    "artifact lifecycle writer has no runtime executor".into(),
                ));
            }
        };
        execute_module_toggle(
            &self.db,
            &dispatcher,
            Some(ModuleEffectivePolicyTransitionCoordinator::new(
                self.infrastructure.clone(),
                SeaOrmModulePolicyRevisionConsumer::new(self.db.clone()),
            )),
            ModuleLifecycleToggleRequest {
                tenant_id: request.tenant_id,
                module_slug: request.module_slug.to_string(),
                enabled: request.enabled,
                context: request.context.clone(),
                expected_revision: request.expected_revision,
                recovery_source_id: request.recovery_source_id,
                effective_enabled_modules,
                ordering_enabled_modules,
                previous_override_enabled,
                requested_override_enabled: request.requested_override_enabled,
                current_settings,
                policy_transition,
                static_settings_schema: self.static_settings_schema.as_ref().and_then(
                    |(slug, schema)| {
                        let is_static = matches!(
                            catalog
                                .get(request.module_slug)
                                .map(|definition| &definition.source),
                            Some(
                                ModuleDefinitionSource::PlatformNative { .. }
                                    | ModuleDefinitionSource::PromotedNative { .. }
                            )
                        );
                        (slug == request.module_slug && is_static).then(|| schema.clone())
                    },
                ),
            },
        )
        .await
        .map_err(ModuleLifecycleDbWriterError::Lifecycle)
    }

    /// Returns one recovery plan only when it belongs to the authenticated
    /// tenant. Hosts must not load a plan globally and filter it after reading
    /// owner state.
    pub async fn recovery_plan(
        &self,
        tenant_id: Uuid,
        operation_id: Uuid,
    ) -> Result<ModuleOperationRecoveryPlan, ModuleLifecycleDbWriterError> {
        module_operation_recovery_plan(&self.db, tenant_id, operation_id)
            .await
            .map_err(ModuleLifecycleDbWriterError::Recovery)
    }

    /// Retries only a post-hook failure using the exact persisted tenant
    /// override state committed by the original operation. Serving availability
    /// may differ while Product co-requisites are staged and is not a retry gate.
    pub async fn retry_post_hook(
        &self,
        command: ModuleLifecycleRecoveryCommand,
    ) -> Result<ModuleOperationRecoveryPlan, ModuleLifecycleDbWriterError> {
        validate_recovery_command(&command)?;
        let catalog = self.definition_catalog()?;
        let dispatcher = match (self.static_registry, self.artifact_executor) {
            (Some(registry), Some(executor)) => {
                ModuleExecutionDispatcher::new(&catalog, registry).with_artifact_executor(executor)
            }
            (Some(registry), None) => ModuleExecutionDispatcher::new(&catalog, registry),
            (None, Some(executor)) => ModuleExecutionDispatcher::artifact_only(&catalog, executor),
            (None, None) => {
                return Err(ModuleLifecycleDbWriterError::Configuration(
                    "artifact lifecycle writer has no runtime executor".into(),
                ));
            }
        };
        let operation = retry_failed_post_hook_operation(
            &self.db,
            &dispatcher,
            ModulePostHookRetryRequest {
                operation_id: command.operation_id,
                context: command.context.clone(),
                expected_revision: command.expected_revision,
            },
        )
        .await
        .map_err(ModuleLifecycleDbWriterError::Recovery)?;
        module_operation_recovery_plan(&self.db, command.tenant_id, operation.id)
            .await
            .map_err(ModuleLifecycleDbWriterError::Recovery)
    }

    /// Compensates a post-hook failure only while the exact committed tenant
    /// override still matches the original requested intent. The reverse
    /// transition restores the original explicit override; an inherited
    /// predecessor clears the intent while retaining any settings row.
    pub async fn compensate_failed_operation(
        &self,
        command: ModuleLifecycleRecoveryCommand,
    ) -> Result<crate::ModuleLifecycleToggleResult, ModuleLifecycleDbWriterError> {
        validate_recovery_command(&command)?;
        let plan = self
            .recovery_plan(command.tenant_id, command.operation_id)
            .await?;
        if plan.issue != ModuleOperationIssue::PostHookFailed {
            return Err(ModuleLifecycleDbWriterError::Recovery(
                ModuleOperationRecoveryError::NotRetryable(plan.issue.as_str().to_string()),
            ));
        }
        if !plan.override_state_recorded {
            return Err(ModuleLifecycleDbWriterError::Recovery(
                ModuleOperationRecoveryError::NotRetryable(
                    "selected_intent_state_unavailable".to_string(),
                ),
            ));
        }
        let (_, current_override_enabled, effective_enabled_modules, _) = self
            .recovery_policy_context(plan.tenant_id, &plan.module_slug)
            .await?;
        let current_effective_enabled = effective_enabled_modules.contains(&plan.module_slug);
        let reverse_enabled = !plan.requested_enabled;
        let requested_by = Some(command.context.actor_id.to_string());
        let replay_request = ModuleOperationRequest {
            tenant_id: plan.tenant_id,
            module_slug: plan.module_slug.clone(),
            requested_enabled: reverse_enabled,
            previous_effective_enabled: current_effective_enabled,
            requested_by: requested_by.clone(),
            trace_id: Some(command.context.trace_id.clone()),
            correlation_id: command.context.correlation_id.to_string(),
            idempotency_key: Some(command.context.idempotency_key),
            recovery_source_id: Some(command.operation_id),
            expected_revision: Some(command.expected_revision),
        };
        if ModuleOperationJournal::replay_idempotent_command(&self.db, &replay_request)
            .await
            .map_err(map_idempotency_command_error)?
            .is_some()
        {
            return self
                .apply_override_with_operation_context(OverrideOperationRequest {
                    tenant_id: plan.tenant_id,
                    module_slug: &plan.module_slug,
                    enabled: reverse_enabled,
                    requested_override_enabled: plan.previous_override_enabled,
                    context: &command.context,
                    expected_revision: command.expected_revision,
                    recovery_source_id: Some(command.operation_id),
                })
                .await;
        }
        // A reverse hook is still external execution: matching override
        // state does not establish the original hook's identity or that its
        // effects have stopped. Existing idempotent replays above remain
        // readable; never start a new compensation without that evidence.
        if !plan.retryable {
            return Err(ModuleLifecycleDbWriterError::Recovery(
                ModuleOperationRecoveryError::NotRetryable(
                    crate::recovery::RECOVERY_EVIDENCE_UNAVAILABLE.to_string(),
                ),
            ));
        }
        if current_override_enabled != plan.requested_override_enabled {
            return Err(ModuleLifecycleDbWriterError::Recovery(
                ModuleOperationRecoveryError::StateMismatch {
                    requested_override_enabled: plan.requested_override_enabled,
                    current_override_enabled,
                },
            ));
        }
        if reverse_enabled
            && matches!(
                self.definition_catalog()?
                    .get(&plan.module_slug)
                    .map(|definition| &definition.source),
                Some(
                    ModuleDefinitionSource::PlatformNative { .. }
                        | ModuleDefinitionSource::PromotedNative { .. }
                )
            )
            && !self
                .static_settings_schema
                .as_ref()
                .is_some_and(|(slug, _)| slug == &plan.module_slug)
        {
            return Err(ModuleLifecycleDbWriterError::Configuration(
                "static settings schema is required to compensate an enable transition".into(),
            ));
        }
        self.apply_override_with_operation_context(OverrideOperationRequest {
            tenant_id: plan.tenant_id,
            module_slug: &plan.module_slug,
            enabled: reverse_enabled,
            requested_override_enabled: plan.previous_override_enabled,
            context: &command.context,
            expected_revision: command.expected_revision,
            recovery_source_id: Some(command.operation_id),
        })
        .await
    }

    fn require_grantable_native(
        &self,
        slug: &str,
    ) -> Result<Arc<ModuleDefinitionCatalog>, PortError> {
        let catalog = self.definition_catalog().map_err(grant_unavailable)?;
        let definition = catalog.get(slug).ok_or_else(|| {
            PortError::not_found("modules.native_grant_module_not_found", "Unknown module")
        })?;
        if !is_grantable_native(definition) {
            return Err(PortError::validation(
                "modules.native_grant_fixed",
                "Only optional native modules support tenant assignment",
            ));
        }
        Ok(catalog)
    }

    pub async fn native_module_grant(
        &self,
        tenant_id: Uuid,
        slug: &str,
    ) -> Result<NativeModuleGrant, PortError> {
        self.require_grantable_native(slug)?;
        let tx = crate::backend::begin_snapshot_transaction(&self.db)
            .await
            .map_err(grant_unavailable)?;
        crate::backend::set_tenant_scope(&tx, tenant_id)
            .await
            .map_err(grant_unavailable)?;
        let inputs = load_tenant_policy_inputs(&tx, tenant_id)
            .await
            .map_err(grant_unavailable)?;
        let snapshot = StaticTenantLifecycleStore::snapshot(&tx, tenant_id, slug)
            .await
            .map_err(grant_unavailable)?;
        tx.commit().await.map_err(grant_unavailable)?;
        Ok(NativeModuleGrant {
            module_slug: slug.to_string(),
            allowed: !inputs.denied_native.contains(slug),
            revision: snapshot.revision,
        })
    }

    pub async fn native_module_assignments(
        &self,
        tenant_id: Uuid,
    ) -> Result<Vec<NativeModuleAssignment>, PortError> {
        let catalog = self.definition_catalog().map_err(grant_unavailable)?;
        let slugs = catalog
            .definitions()
            .filter(|definition| is_grantable_native(definition))
            .map(|definition| definition.slug.clone())
            .collect::<Vec<_>>();
        if slugs.is_empty() {
            return Ok(Vec::new());
        }
        let runtime_inputs = self
            .runtime_policy_inputs(&catalog, tenant_id)
            .await
            .map_err(grant_unavailable)?;
        let tx = crate::backend::begin_snapshot_transaction(&self.db)
            .await
            .map_err(grant_unavailable)?;
        crate::backend::set_tenant_scope(&tx, tenant_id)
            .await
            .map_err(grant_unavailable)?;
        let inputs = load_tenant_policy_inputs(&tx, tenant_id)
            .await
            .map_err(grant_unavailable)?;
        let revisions = StaticTenantLifecycleStore::snapshots(&tx, tenant_id, slugs)
            .await
            .map_err(grant_unavailable)?;
        tx.commit().await.map_err(grant_unavailable)?;
        let policy = self
            .effective_policy_from_overrides(&catalog, inputs.clone(), &runtime_inputs)
            .await
            .map_err(grant_unavailable)?;
        let intent = inputs
            .overrides
            .into_iter()
            .map(|entry| (entry.module_slug, entry.enabled))
            .collect::<HashMap<_, _>>();
        let defaults = self.default_enabled_modules.iter().collect::<HashSet<_>>();

        revisions
            .into_iter()
            .map(|(slug, snapshot)| {
                let effective = policy.get_decision(&slug).ok_or_else(|| {
                    grant_unavailable(format_args!("missing policy decision for {slug}"))
                })?;
                Ok(NativeModuleAssignment {
                    tenant_enabled: intent.get(&slug).copied(),
                    default_enabled: defaults.contains(&slug),
                    effective: effective.clone().into(),
                    grant: NativeModuleGrant {
                        allowed: !inputs.denied_native.contains(&slug),
                        module_slug: slug,
                        revision: snapshot.revision,
                    },
                })
            })
            .collect()
    }

    /// The supplied authority check fences the acting credential and membership.
    /// The settlement check observes its deadline before committing or returning
    /// a stored result. A retryable denial keeps the key bound to the same request.
    pub async fn set_native_module_grant<A, F, S>(
        &self,
        command: NativeModuleGrantCommand,
        authorize: F,
        settle_authority: S,
    ) -> Result<NativeModuleGrant, PortError>
    where
        F: for<'tx> FnOnce(
            &'tx sea_orm::DatabaseTransaction,
        ) -> BoxFuture<'tx, Result<A, PortError>>,
        S: for<'tx> FnOnce(
            &'tx sea_orm::DatabaseTransaction,
            A,
        ) -> BoxFuture<'tx, Result<(), PortError>>,
    {
        let tenant_id = command
            .context
            .tenant_id
            .filter(|id| !id.is_nil())
            .ok_or_else(|| {
                PortError::validation(
                    "modules.native_grant_tenant_invalid",
                    "Target tenant is required",
                )
            })?;
        if command.acting_tenant_id.is_nil() {
            return Err(PortError::validation(
                "modules.native_grant_actor_invalid",
                "Acting tenant is required",
            ));
        }
        command.context.validate().map_err(|error| {
            PortError::validation("modules.native_grant_context_invalid", error.to_string())
        })?;
        let slug = &command.module_slug;
        let admission = idempotency::admit(
            &self.db,
            idempotency::OwnerOperationScope::Tenant(tenant_id),
            STATIC_LIFECYCLE_OWNER_SLUG,
            &command.context.idempotency_key.to_string(),
            "native_grant",
            &(
                command.acting_tenant_id,
                command.context.actor_id,
                slug,
                command.allowed,
                command.expected_revision,
            ),
        )
        .await?;
        let lease = match admission {
            Admission::Run(lease) => lease,
            replay => {
                let tx = crate::backend::begin_fenced_transaction(&self.db)
                    .await
                    .map_err(grant_unavailable)?;
                let authority = authorize(&tx).await?;
                settle_authority(&tx, authority).await?;
                tx.commit().await.map_err(grant_unavailable)?;
                return match replay {
                    Admission::Replay(value) => {
                        serde_json::from_value(value).map_err(grant_unavailable)
                    }
                    Admission::ReplayError(error) => Err(error),
                    Admission::Run(_) => unreachable!("new commands are handled above"),
                };
            }
        };

        let result = async {
            let catalog = self.require_grantable_native(slug)?;
            let runtime = self
                .runtime_policy_inputs(&catalog, tenant_id)
                .await
                .map_err(grant_unavailable)?;
            let tx = crate::backend::begin_fenced_transaction(&self.db)
                .await
                .map_err(grant_unavailable)?;
            let result = async {
                let authority = authorize(&tx).await?;
                idempotency::lock_current(&tx, lease).await?;
                crate::backend::set_tenant_scope(&tx, tenant_id)
                    .await
                    .map_err(grant_unavailable)?;
                crate::settings_transition_fence::lock_and_check(&tx, tenant_id, slug)
                    .await
                    .map_err(grant_unavailable)?;
                StaticTenantLifecycleStore::claim_without_reclaim(
                    &tx,
                    tenant_id,
                    slug,
                    command.expected_revision,
                    lease.token,
                )
                .await
                .map_err(|error| match error {
                    StaticTenantLifecycleStoreError::RevisionConflict { .. } => {
                        PortError::conflict(
                            "modules.native_grant_revision_conflict",
                            error.to_string(),
                        )
                    }
                    _ => grant_unavailable(error),
                })?;

                let consumer = SeaOrmModulePolicyRevisionConsumer::new(self.db.clone());
                let cursor_key = "module.lifecycle";
                let cursor = consumer
                    .lock_cursor_state_in_transaction(&tx, tenant_id, cursor_key)
                    .await
                    .map_err(grant_unavailable)?;
                let mut inputs = load_tenant_policy_inputs(&tx, tenant_id)
                    .await
                    .map_err(grant_unavailable)?;
                let mut revision = command.expected_revision;
                if command.allowed == inputs.denied_native.contains(slug) {
                    let previous = self
                        .effective_policy_from_overrides(&catalog, inputs.clone(), &runtime)
                        .await
                        .map_err(grant_unavailable)?;
                    if command.allowed {
                        inputs.denied_native.remove(slug);
                    } else {
                        inputs.denied_native.insert(slug.clone());
                    }
                    let next = self
                        .effective_policy_from_overrides(&catalog, inputs, &runtime)
                        .await
                        .map_err(grant_unavailable)?;
                    let cursor = consumer
                        .resync_if_current_in_transaction(
                            &tx,
                            tenant_id,
                            cursor_key,
                            &cursor,
                            previous.policy_revision(),
                        )
                        .await
                        .map_err(grant_unavailable)?;
                    TenantModuleStateStore::persist_allowed(&tx, tenant_id, slug, command.allowed)
                        .await
                        .map_err(grant_unavailable)?;
                    revision = StaticTenantLifecycleStore::advance_settings(
                        &tx,
                        tenant_id,
                        slug,
                        command.expected_revision,
                        lease.token,
                    )
                    .await
                    .map_err(grant_unavailable)?;
                    let transition = ModulePolicyRevisionTransition {
                        previous_revision: cursor.current_revision,
                        next_revision: next.policy_revision().to_string(),
                    };
                    ModuleEffectivePolicyTransitionCoordinator::new(
                        self.infrastructure.clone(),
                        consumer,
                    )
                    .publish_and_advance(&tx, &command.context, cursor_key, &transition)
                    .await
                    .map_err(grant_unavailable)?;
                }
                StaticTenantLifecycleStore::release_settings(&tx, tenant_id, slug, lease.token)
                    .await
                    .map_err(grant_unavailable)?;
                let result = NativeModuleGrant {
                    module_slug: slug.clone(),
                    allowed: command.allowed,
                    revision,
                };
                idempotency::complete(&tx, lease, &result).await?;
                settle_authority(&tx, authority).await?;
                Ok::<_, PortError>(result)
            }
            .await;
            match result {
                Ok(result) => {
                    tx.commit().await.map_err(grant_unavailable)?;
                    Ok(result)
                }
                Err(error) => {
                    tx.rollback().await.map_err(grant_unavailable)?;
                    Err(error)
                }
            }
        }
        .await;
        if let Err(error) = &result {
            if error.retryable {
                idempotency::release_retryable(&self.db, lease, error).await?;
            } else {
                idempotency::fail(&self.db, lease, error).await?;
            }
        }
        result
    }

    /// Applies trusted, normalized static-module settings through the same
    /// tenant/module aggregate used by enablement and recovery. This owner
    /// admits the request before claiming the aggregate, advances the revision
    /// in the settings transaction, and persists its exact result for replay.
    pub async fn update_static_normalized_settings(
        &self,
        command: ModuleLifecycleSettingsCommand,
    ) -> Result<ModuleLifecycleSettingsResult, ModuleLifecycleDbWriterError> {
        self.update_static_settings_with_requirements(command, &[])
            .await
    }

    /// Prepare a settings command with the immutable schema bound to its receipt.
    /// The supplied schema is trusted host registration evidence for new work.
    pub async fn prepare_static_settings(
        db: &DatabaseConnection,
        mut command: ModuleLifecycleSettingsCommand,
        active_schema: impl FnOnce() -> Result<
            std::collections::HashMap<String, rustok_settings::ModuleSettingSpec>,
            ModuleLifecycleDbWriterError,
        > + Send,
    ) -> Result<StaticSettingsPreparation, ModuleLifecycleDbWriterError> {
        use crate::static_settings_schema_archive::ArchivedSchema;
        use idempotency::ReceiptObservation;

        validate_settings_command(&command)?;
        let scope = idempotency::OwnerOperationScope::Tenant(command.tenant_id);
        let key = command.context.idempotency_key.to_string();
        let existing =
            idempotency::operation_for_receipt(db, scope, STATIC_LIFECYCLE_OWNER_SLUG, &key)
                .await
                .map_err(ModuleLifecycleDbWriterError::OperationReceipt)?;
        let (schema, active_schema, rollout_revision) = match existing.as_deref() {
            None => {
                let revision = crate::distribution_rollout::settings_write_revision(db)
                    .await
                    .map_err(map_settings_transition_fence_error)?;
                let schema = active_schema()?;
                (
                    ArchivedSchema::new(schema).map_err(database_error)?,
                    None,
                    Some(revision),
                )
            }
            Some(STATIC_LIFECYCLE_SETTINGS_OPERATION) => {
                // Legacy receipts can only be observed if the deployed hash
                // matches exactly. They cannot resume work without provenance.
                let schema = active_schema()?;
                (
                    ArchivedSchema::new(schema).map_err(database_error)?,
                    None,
                    None,
                )
            }
            Some(operation) => {
                let digest = ArchivedSchema::digest_from_operation(operation)
                    .ok_or(ModuleLifecycleExecutionError::IdempotencyConflict)?;
                let schema = ArchivedSchema::find(db, &command.module_slug, digest)
                    .await
                    .map_err(database_error)?
                    .ok_or_else(settings_schema_evidence_unavailable)?;
                (schema, Some(active_schema), None)
            }
        };
        command.settings = rustok_settings::normalize_module_settings(
            &command.module_slug,
            &schema.schema,
            command.settings,
        )
        .map_err(|error| {
            if existing.is_some() {
                ModuleLifecycleExecutionError::IdempotencyConflict.into()
            } else {
                ModuleLifecycleDbWriterError::InvalidSettingsCommand(error.to_string())
            }
        })?;
        let rollout_revision = if let Some(operation) = existing.as_deref() {
            match idempotency::observe_receipt(
                db,
                scope,
                STATIC_LIFECYCLE_OWNER_SLUG,
                &key,
                operation,
                &ModuleLifecycleSettingsReceiptRequest::from(&command),
            )
            .await
            .map_err(ModuleLifecycleDbWriterError::OperationReceipt)?
            {
                ReceiptObservation::Completed(value) => {
                    return decode_static_settings_receipt(value)
                        .map(StaticSettingsPreparation::Replay);
                }
                ReceiptObservation::Failed(error) => {
                    return Err(ModuleLifecycleDbWriterError::OperationReceipt(error));
                }
                ReceiptObservation::Missing => {
                    return Err(ModuleLifecycleDbWriterError::OperationReceipt(
                        PortError::unavailable(
                            "modules.static_settings_receipt_changed",
                            "settings receipt changed during replay",
                        ),
                    ));
                }
                ReceiptObservation::Processing | ReceiptObservation::Released => {
                    let revision = crate::distribution_rollout::settings_write_revision(db)
                        .await
                        .map_err(map_settings_transition_fence_error)?;
                    let resolve = active_schema.ok_or_else(settings_schema_evidence_unavailable)?;
                    let active = resolve()?;
                    if ArchivedSchema::new(active)
                        .map_err(database_error)?
                        .operation()
                        != operation
                    {
                        return Err(settings_schema_evidence_unavailable());
                    }
                    revision
                }
            }
        } else {
            rollout_revision
                .ok_or_else(|| database_error("prepared settings rollout revision missing"))?
        };
        Ok(StaticSettingsPreparation::Write(Box::new(
            PreparedStaticSettings {
                command,
                schema,
                rollout_revision,
            },
        )))
    }

    /// Persist the domain-validated document while binding the receipt to the
    /// original schema-normalized command, before contextual transformations.
    pub async fn update_prepared_static_settings(
        &self,
        prepared: &PreparedStaticSettings,
        settings: serde_json::Value,
        requirements: &[StaticSettingRequirement<'_>],
    ) -> Result<ModuleLifecycleSettingsResult, ModuleLifecycleDbWriterError> {
        if settings != prepared.command.settings {
            let normalized = rustok_settings::normalize_module_settings(
                &prepared.command.module_slug,
                prepared.schema(),
                settings.clone(),
            )
            .map_err(|error| {
                ModuleLifecycleDbWriterError::InvalidSettingsCommand(error.to_string())
            })?;
            if normalized != settings {
                return Err(ModuleLifecycleDbWriterError::InvalidSettingsCommand(
                    "the domain-validated document is not materialized under the admitted schema"
                        .into(),
                ));
            }
        }
        let mut command = prepared.command.clone();
        command.settings = settings;
        self.write_static_settings(command, requirements, Some(prepared))
            .await
    }

    /// Keeps dormant fields unchanged unless their prerequisites are effective.
    /// Completed receipt replay precedes this admission check.
    pub async fn update_static_settings_with_requirements(
        &self,
        command: ModuleLifecycleSettingsCommand,
        requirements: &[StaticSettingRequirement<'_>],
    ) -> Result<ModuleLifecycleSettingsResult, ModuleLifecycleDbWriterError> {
        self.write_static_settings(command, requirements, None)
            .await
    }

    async fn write_static_settings(
        &self,
        command: ModuleLifecycleSettingsCommand,
        requirements: &[StaticSettingRequirement<'_>],
        prepared: Option<&PreparedStaticSettings>,
    ) -> Result<ModuleLifecycleSettingsResult, ModuleLifecycleDbWriterError> {
        validate_settings_command(&command)?;
        let catalog = self.definition_catalog()?;
        let definition = catalog.get(&command.module_slug).ok_or_else(|| {
            ModuleLifecycleDbWriterError::UnknownModule(command.module_slug.clone())
        })?;
        if !matches!(
            &definition.source,
            ModuleDefinitionSource::PlatformNative { .. }
                | ModuleDefinitionSource::PromotedNative { .. }
        ) {
            return Err(ModuleLifecycleDbWriterError::ArtifactSettings {
                module_slug: command.module_slug,
                reason: "artifact settings must use owner-resolved admitted schema validation",
            });
        }
        let rollout_revision = match prepared {
            Some(prepared) => prepared.rollout_revision,
            None => crate::distribution_rollout::settings_rollout_revision(&self.db)
                .await
                .map_err(map_settings_transition_fence_error)?,
        };
        let operation = if let Some(prepared) = prepared {
            prepared
                .schema
                .retain(&self.db, &command.module_slug)
                .await
                .map_err(database_error)?;
            prepared.schema.operation()
        } else {
            STATIC_LIFECYCLE_SETTINGS_OPERATION.to_string()
        };
        let receipt_request = ModuleLifecycleSettingsReceiptRequest::from(
            prepared.map_or(&command, |prepared| &prepared.command),
        );
        let lease = match idempotency::admit(
            &self.db,
            idempotency::OwnerOperationScope::Tenant(command.tenant_id),
            STATIC_LIFECYCLE_OWNER_SLUG,
            &command.context.idempotency_key.to_string(),
            &operation,
            &receipt_request,
        )
        .await
        .map_err(ModuleLifecycleDbWriterError::OperationReceipt)?
        {
            Admission::Replay(value) => {
                return decode_static_settings_receipt(value);
            }
            Admission::ReplayError(error) => {
                return Err(ModuleLifecycleDbWriterError::OperationReceipt(error));
            }
            Admission::Run(lease) => {
                let claim = crate::settings_claim::claim(
                    &self.db,
                    command.tenant_id,
                    &command.module_slug,
                    command.expected_revision,
                    lease,
                )
                .await
                .map_err(map_settings_claim_error);
                if let Err(error) = claim {
                    // A database failure can be returned after the claim write
                    // committed. Preserve the processing receipt and request hash
                    // until lease recovery: deleting it would let a different
                    // request reuse the same key and inherit an uncertain claim.
                    if matches!(
                        error,
                        ModuleLifecycleDbWriterError::Database(_)
                            | ModuleLifecycleDbWriterError::OperationReceipt(_)
                            | ModuleLifecycleDbWriterError::Lifecycle(
                                ModuleLifecycleExecutionError::OperationInProgress { .. }
                            )
                    ) {
                        return Err(error);
                    }
                    self.fail_static_settings_operation(lease, &error)
                        .await
                        .map_err(|receipt_error| {
                            database_error(format!(
                                "{error}; additionally, finalizing the operation receipt failed: {receipt_error}"
                            ))
                        })?;
                    return Err(error);
                }
                lease
            }
        };

        // This early check rejects an already visible transition. The same
        // check must be repeated under the shared lock in the transaction
        // below; this read alone cannot fence concurrent checkpoint creation.
        if let Err(error) = self
            .reject_unverifiable_rollout_settings_write(
                &self.db,
                command.tenant_id,
                &command.module_slug,
            )
            .await
        {
            self.abandon_static_settings_operation(
                lease,
                command.tenant_id,
                &command.module_slug,
                &error,
            )
            .await?;
            return Err(error);
        }

        // The durable settings claim is still held. A grant command must
        // acquire that same tenant/module aggregate before changing allowance.
        let intent = load_tenant_policy_inputs(&self.db, command.tenant_id)
            .await
            .and_then(|state| {
                if definition.kind == ModuleDefinitionKind::Optional
                    && state.denied_native.contains(&command.module_slug)
                {
                    return Err(ModuleOperationStoreError::ModuleNotEnabled(
                        command.module_slug.clone(),
                    )
                    .into());
                }
                Ok(override_enabled(&state.overrides, &command.module_slug))
            });
        let current_enabled = match intent {
            Ok(enabled) => enabled,
            Err(error) => {
                self.abandon_static_settings_operation(
                    lease,
                    command.tenant_id,
                    &command.module_slug,
                    &error,
                )
                .await?;
                return Err(error);
            }
        };
        let current_settings = match self.settings(command.tenant_id, &command.module_slug).await {
            Ok(settings) => settings,
            Err(error) => {
                self.abandon_static_settings_operation(
                    lease,
                    command.tenant_id,
                    &command.module_slug,
                    &error,
                )
                .await?;
                return Err(error);
            }
        };
        // This is recorded intent with the platform default applied. It is
        // not the full effective policy: dependencies and runtime or
        // maintenance restrictions can independently deny availability.
        let current_defaulted_enabled = current_enabled.unwrap_or_else(|| {
            definition.kind == ModuleDefinitionKind::Core
                || self.default_enabled_modules.contains(&definition.slug)
        });
        if let (Some(expected_enabled), Some(expected_settings)) =
            (command.expected_enabled, command.expected_settings.as_ref())
            && (current_defaulted_enabled != expected_enabled
                || current_settings != *expected_settings)
        {
            let error = ModuleLifecycleDbWriterError::SettingsSnapshotConflict;
            self.abandon_static_settings_operation(
                lease,
                command.tenant_id,
                &command.module_slug,
                &error,
            )
            .await?;
            return Err(error);
        }

        let changed_fields: Vec<_> = requirements
            .iter()
            .filter(|field| {
                command.settings.get(field.key)
                    != current_settings.get(field.key).or(field.default_value)
            })
            .collect();
        if !changed_fields.is_empty() {
            let admission = self.effective_policy(command.tenant_id).await.and_then(|policy| {
                if let Some(field) = changed_fields.iter().find(|field| {
                    field.required_modules.iter().any(|slug| !policy.contains(slug))
                }) {
                    return Err(ModuleLifecycleDbWriterError::InvalidSettingsCommand(format!(
                        "Setting '{}' is unavailable while its required modules are disabled",
                        field.key,
                    )));
                }
                Ok(())
            });
            if let Err(error) = admission {
                self.abandon_static_settings_operation(
                    lease,
                    command.tenant_id,
                    &command.module_slug,
                    &error,
                )
                .await?;
                return Err(error);
            }
        }

        // A PostgreSQL transaction may have read the receipt before waiting
        // for the shared checkpoint lock. Force a fresh statement snapshot
        // after that wait even if the database default is REPEATABLE READ.
        let transaction_result = crate::backend::begin_fenced_transaction(&self.db).await;
        let transaction = match transaction_result {
            Ok(transaction) => transaction,
            Err(error) => {
                let error = database_error(error);
                self.abandon_static_settings_operation(
                    lease,
                    command.tenant_id,
                    &command.module_slug,
                    &error,
                )
                .await?;
                return Err(error);
            }
        };
        if let Err(error) = crate::backend::set_tenant_scope(&transaction, command.tenant_id).await
        {
            let error = database_error(error);
            // Never clean up an aggregate or receipt while its transaction is
            // live, or if rollback itself has an uncertain outcome.
            transaction.rollback().await.map_err(|rollback_error| {
                database_error(format!(
                    "{error}; additionally, rollback of static settings failed: {rollback_error}"
                ))
            })?;
            self.abandon_static_settings_operation(
                lease,
                command.tenant_id,
                &command.module_slug,
                &error,
            )
            .await?;
            return Err(error);
        }
        let result = async {
            // Defaulted intent for the result projection: recorded intent
            // wins; without intent the platform default applies
            // (Core and default-enabled modules). A settings save itself
            // records no intent (see `persist_settings`).
            crate::settings_claim::lock_receipt(&transaction, lease)
                .await
                .map_err(map_settings_claim_error)?;
            crate::settings_transition_fence::lock_and_check_at(
                &transaction,
                command.tenant_id,
                &command.module_slug,
                Some(rollout_revision),
            )
            .await
            .map_err(map_settings_transition_fence_error)?;
            let platform_default_enabled = definition.kind == ModuleDefinitionKind::Core
                || self.default_enabled_modules.contains(&definition.slug);
            let state = TenantModuleStateStore::persist_settings(
                &transaction,
                TenantModuleSettingsRequest {
                    tenant_id: command.tenant_id,
                    module_slug: definition.slug.clone(),
                    settings: command.settings.clone(),
                },
                prepared.map(|prepared| prepared.schema.digest()),
            )
            .await
            .map_err(ModuleLifecycleDbWriterError::Settings)?;
            let revision = StaticTenantLifecycleStore::advance_settings(
                &transaction,
                command.tenant_id,
                &command.module_slug,
                command.expected_revision,
                lease.token,
            )
            .await
            .map_err(map_static_lifecycle_settings_error)?;
            crate::settings_claim::release_in_transaction(
                &transaction,
                command.tenant_id,
                &command.module_slug,
                lease,
            )
            .await
            .map_err(map_settings_claim_error)?;
            let result = ModuleLifecycleSettingsResult {
                module_slug: state.module_slug,
                enabled: state.enabled.unwrap_or(platform_default_enabled),
                settings: state.settings,
                revision,
            };
            let event = self.infrastructure.event_envelope_for_command(
                &command.context,
                rustok_events::DomainEvent::TenantUpdated {
                    tenant_id: command.tenant_id,
                },
            );
            self.infrastructure
                .write_event(&transaction, event)
                .await
                .map_err(|error| {
                    ModuleLifecycleDbWriterError::Database(format!(
                        "failed to persist tenant module settings event: {error}"
                    ))
                })?;
            idempotency::complete(&transaction, lease, &result)
                .await
                .map_err(ModuleLifecycleDbWriterError::OperationReceipt)?;
            Ok::<_, ModuleLifecycleDbWriterError>(result)
        }
        .await;
        match result {
            Ok(result) => {
                transaction.commit().await.map_err(database_error)?;
                Ok(result)
            }
            Err(error) => {
                // A failed rollback leaves the transaction outcome uncertain. Keep
                // both claims intact; expiry-based reclaim is not reconciliation.
                transaction.rollback().await.map_err(|rollback_error| {
                    database_error(format!(
                        "{error}; additionally, rollback of static settings failed: {rollback_error}"
                    ))
                })?;
                self.abandon_static_settings_operation(
                    lease,
                    command.tenant_id,
                    &command.module_slug,
                    &error,
                )
                .await?;
                Err(error)
            }
        }
    }

    /// Validates and persists artifact settings against the exact immutable
    /// schema selected by the admitted definition. Callers cannot supply a
    /// schema or bypass this owner boundary with a pre-normalized payload.
    pub async fn persist_artifact_settings(
        &self,
        tenant_id: Uuid,
        module_slug: &str,
        settings: serde_json::Value,
    ) -> Result<TenantModuleSettingsRecord, ModuleLifecycleDbWriterError> {
        let catalog = self.definition_catalog()?;
        let definition = catalog
            .get(module_slug)
            .ok_or_else(|| ModuleLifecycleDbWriterError::UnknownModule(module_slug.to_string()))?;
        if !matches!(&definition.source, ModuleDefinitionSource::Artifact { .. }) {
            return Err(ModuleLifecycleDbWriterError::ArtifactSettings {
                module_slug: module_slug.to_string(),
                reason: "static settings require trusted host-manifest normalization",
            });
        }
        artifact_settings::persist(
            &self.db,
            &self.settings_schema_validators,
            tenant_id,
            module_slug,
            settings,
        )
        .await
        .map_err(|error| map_artifact_settings_error(module_slug, error))
    }

    async fn reject_unverifiable_rollout_settings_write<C: ConnectionTrait>(
        &self,
        connection: &C,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<(), ModuleLifecycleDbWriterError> {
        crate::settings_transition_fence::check(connection, tenant_id, module_slug)
            .await
            .map_err(map_settings_transition_fence_error)
    }

    async fn fail_static_settings_operation(
        &self,
        lease: idempotency::Lease,
        error: &ModuleLifecycleDbWriterError,
    ) -> Result<(), ModuleLifecycleDbWriterError> {
        let receipt_error = static_settings_receipt_error(error);
        if receipt_error.retryable {
            // Deleting the receipt would also delete its request fingerprint,
            // allowing a different command to reuse a previously admitted key.
            // Keep it processing for a later exact-request lease retry.
            Ok(())
        } else {
            idempotency::fail(&self.db, lease, &receipt_error)
                .await
                .map_err(ModuleLifecycleDbWriterError::OperationReceipt)
        }
    }

    async fn abandon_static_settings_operation(
        &self,
        lease: idempotency::Lease,
        tenant_id: Uuid,
        module_slug: &str,
        error: &ModuleLifecycleDbWriterError,
    ) -> Result<(), ModuleLifecycleDbWriterError> {
        crate::settings_claim::abandon(&self.db, tenant_id, module_slug, lease)
            .await
            .map_err(|release_error| {
                database_error(format!(
                    "{error}; additionally, releasing the lifecycle claim failed: {release_error}"
                ))
            })?;
        self.fail_static_settings_operation(lease, error)
            .await
            .map_err(|receipt_error| {
                database_error(format!(
                    "{error}; additionally, finalizing the operation receipt failed: {receipt_error}"
                ))
            })
    }
    /// Confirms that the active owner catalog contains a module before a host
    /// adapter resolves its static-only settings schema.
    pub fn require_module_definition(
        &self,
        module_slug: &str,
    ) -> Result<(), ModuleLifecycleDbWriterError> {
        if self.definition_catalog()?.get(module_slug).is_none() {
            return Err(ModuleLifecycleDbWriterError::UnknownModule(
                module_slug.to_string(),
            ));
        }
        Ok(())
    }

    /// Reads the tenant's explicit enablement intent. Missing and inherited
    /// intent both return `None`; this read does not fence concurrent writes.
    pub async fn tenant_override_enabled(
        &self,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<Option<bool>, ModuleLifecycleDbWriterError> {
        if tenant_id.is_nil() || !is_valid_module_slug(module_slug) {
            return Err(ModuleLifecycleDbWriterError::Lifecycle(
                ModuleLifecycleExecutionError::InvalidCommandIdentity,
            ));
        }
        self.require_module_definition(module_slug)?;
        Ok(
            TenantModuleStateStore::read(&self.db, tenant_id, module_slug)
                .await
                .map_err(|error| ModuleLifecycleDbWriterError::Database(error.to_string()))?
                .and_then(|state| state.enabled),
        )
    }

    /// Returns the static lifecycle revision without materializing an override
    /// row for inherited/default state. Artifact installations expose their
    /// separate tenant-lifecycle snapshot through the installation owner.
    pub async fn static_lifecycle_snapshot(
        &self,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<StaticTenantLifecycleSnapshot, ModuleLifecycleDbWriterError> {
        let catalog = self.definition_catalog()?;
        let definition = catalog
            .get(module_slug)
            .ok_or_else(|| ModuleLifecycleDbWriterError::UnknownModule(module_slug.to_string()))?;
        if !matches!(
            &definition.source,
            ModuleDefinitionSource::PlatformNative { .. }
                | ModuleDefinitionSource::PromotedNative { .. }
        ) {
            return Err(ModuleLifecycleDbWriterError::ArtifactSettings {
                module_slug: module_slug.to_string(),
                reason: "artifact lifecycle uses the admitted installation aggregate",
            });
        }
        StaticTenantLifecycleStore::snapshot(&self.db, tenant_id, module_slug)
            .await
            .map_err(|error| ModuleLifecycleDbWriterError::Database(error.to_string()))
    }

    /// Loads revision snapshots for one registry-owned static module set in a
    /// single query. This read intentionally does not materialize aggregate or
    /// override rows for inherited/default state.
    pub async fn static_lifecycle_snapshots(
        &self,
        tenant_id: Uuid,
        module_slugs: impl IntoIterator<Item = String>,
    ) -> Result<BTreeMap<String, StaticTenantLifecycleSnapshot>, ModuleLifecycleDbWriterError> {
        self.static_lifecycle_snapshots_on(&self.db, tenant_id, module_slugs)
            .await
    }

    /// Reads the tenant overrides used for effective availability and the
    /// static lifecycle CAS revisions in one database snapshot. A registry
    /// row must not pair status from before a write with its new revision.
    pub async fn static_registry_lifecycle_snapshot(
        &self,
        tenant_id: Uuid,
        module_slugs: impl IntoIterator<Item = String>,
    ) -> Result<
        (
            ModuleEffectivePolicy,
            BTreeMap<String, StaticTenantLifecycleSnapshot>,
        ),
        ModuleLifecycleDbWriterError,
    > {
        let catalog = self.definition_catalog()?;
        let runtime_inputs = self.runtime_policy_inputs(&catalog, tenant_id).await?;
        let transaction = crate::backend::begin_snapshot_transaction(&self.db)
            .await
            .map_err(database_error)?;
        let overrides = load_tenant_policy_inputs(&transaction, tenant_id).await?;
        let revisions = self
            .static_lifecycle_snapshots_on(&transaction, tenant_id, module_slugs)
            .await?;
        transaction.commit().await.map_err(database_error)?;
        let policy = self
            .effective_policy_from_overrides(&catalog, overrides, &runtime_inputs)
            .await?;
        Ok((policy, revisions))
    }

    async fn static_lifecycle_snapshots_on(
        &self,
        db: &impl ConnectionTrait,
        tenant_id: Uuid,
        module_slugs: impl IntoIterator<Item = String>,
    ) -> Result<BTreeMap<String, StaticTenantLifecycleSnapshot>, ModuleLifecycleDbWriterError> {
        let catalog = self.definition_catalog()?;
        let module_slugs = module_slugs.into_iter().collect::<Vec<_>>();
        for module_slug in &module_slugs {
            let definition = catalog.get(module_slug).ok_or_else(|| {
                ModuleLifecycleDbWriterError::UnknownModule(module_slug.to_string())
            })?;
            if !matches!(
                &definition.source,
                ModuleDefinitionSource::PlatformNative { .. }
                    | ModuleDefinitionSource::PromotedNative { .. }
            ) {
                return Err(ModuleLifecycleDbWriterError::ArtifactSettings {
                    module_slug: module_slug.to_string(),
                    reason: "artifact lifecycle uses the admitted installation aggregate",
                });
            }
        }
        StaticTenantLifecycleStore::snapshots(db, tenant_id, module_slugs)
            .await
            .map_err(|error| ModuleLifecycleDbWriterError::Database(error.to_string()))
    }

    /// Resolves Core/default/tenant-override availability from the same owner
    /// catalog and tenant-state source used by lifecycle commands.
    pub async fn effective_enabled_modules(
        &self,
        tenant_id: Uuid,
    ) -> Result<HashSet<String>, ModuleLifecycleDbWriterError> {
        Ok(self
            .effective_policy(tenant_id)
            .await?
            .into_enabled_modules())
    }

    /// Returns explicit tenant override rows without exposing owner tables to
    /// GraphQL, native, or admin adapters.
    pub async fn tenant_override_snapshots(
        &self,
        tenant_id: Uuid,
        limit: u32,
    ) -> Result<Vec<TenantModuleOverrideSnapshot>, ModuleLifecycleDbWriterError> {
        self.tenant_override_snapshots_on(&self.db, tenant_id, limit, TenantOverrideSelection::All)
            .await
    }

    async fn tenant_override_snapshots_on(
        &self,
        db: &impl ConnectionTrait,
        tenant_id: Uuid,
        limit: u32,
        selection: TenantOverrideSelection<'_>,
    ) -> Result<Vec<TenantModuleOverrideSnapshot>, ModuleLifecycleDbWriterError> {
        if tenant_id.is_nil() || limit == 0 || limit > MAX_TENANT_MODULE_OVERRIDES {
            return Err(ModuleLifecycleDbWriterError::InvalidTenantOverrideQuery);
        }
        let backend = SupportedBackend::new(db.get_database_backend()).map_err(database_error)?;
        let tenant_keys = crate::backend::sqlite_uuid_keys("?3", "?1");
        let mut values = vec![tenant_id.into(), i64::from(limit).into()];
        let slug_column = match backend {
            SupportedBackend::Postgres => "module_slug",
            SupportedBackend::Sqlite => {
                values.push(backend.uuid_value(tenant_id));
                "t.module_slug"
            }
        };
        let slug_filter = match selection {
            TenantOverrideSelection::All => String::new(),
            TenantOverrideSelection::Exact(slug) => {
                values.push(slug.to_owned().into());
                format!(" AND {slug_column} = {}", backend.placeholder(values.len()))
            }
            // Keep SQLite's independent tenant identity checks even when
            // there are no selected static modules to project.
            TenantOverrideSelection::StaticSlugs([]) => " AND 1 = 0".into(),
            TenantOverrideSelection::StaticSlugs(slugs) => {
                let placeholders = slugs
                    .iter()
                    .map(|slug| {
                        values.push((*slug).to_owned().into());
                        backend.placeholder(values.len())
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                format!(" AND {slug_column} IN ({placeholders})")
            }
        };
        let sql = match backend {
            SupportedBackend::Postgres => format!(
                "SELECT module_slug, enabled, settings, COUNT(*) OVER (PARTITION BY module_slug) AS identity_rows FROM tenant_modules \
                 WHERE tenant_id = $1{slug_filter} ORDER BY module_slug ASC LIMIT $2"
            ),
            SupportedBackend::Sqlite => {
                format!(
                    "WITH identity AS (SELECT COUNT(*) AS parent_count FROM tenant_identity_keys WHERE id COLLATE NOCASE IN ({tenant_keys})) \
                 SELECT t.module_slug AS matched_module, t.module_slug AS module_slug, t.enabled, t.settings, \
                 COUNT(t.module_slug) OVER (PARTITION BY t.module_slug) AS identity_rows, identity.parent_count, \
                 (t.tenant_id = (SELECT id FROM tenant_identity_keys WHERE id COLLATE NOCASE IN ({tenant_keys}) LIMIT 1)) AS matches_parent, \
                 (EXISTS(SELECT 1 FROM tenant_modules WHERE tenant_id COLLATE NOCASE = ?1) AND \
                  EXISTS(SELECT 1 FROM tenant_modules WHERE tenant_id COLLATE NOCASE = ?3)) AS mixed_identity, \
                 EXISTS(SELECT 1 FROM tenant_modules orphan WHERE orphan.tenant_id COLLATE NOCASE IN ({tenant_keys}) AND \
                  NOT EXISTS(SELECT 1 FROM tenant_identity_keys parent WHERE parent.id = orphan.tenant_id)) AS orphaned_identity \
                 FROM identity LEFT JOIN tenant_modules t ON t.tenant_id COLLATE NOCASE IN ({tenant_keys}){slug_filter} \
                 ORDER BY t.module_slug ASC LIMIT ?2"
                )
            }
        };
        let snapshots = db
            .query_all_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                sql,
                values,
            ))
            .await
            .map_err(database_error)?
            .into_iter()
            .map(|row| {
                if matches!(backend, SupportedBackend::Sqlite)
                    && !crate::backend::sqlite_tenant_module_identity(&row).map_err(|error| {
                        ModuleLifecycleDbWriterError::Configuration(error.to_string())
                    })?
                {
                    return Ok(None);
                }
                let identity_rows: i64 =
                    row.try_get("", "identity_rows").map_err(database_error)?;
                if identity_rows != 1 {
                    return Err(ModuleLifecycleDbWriterError::Configuration(
                        "tenant module state has conflicting UUID representations".to_string(),
                    ));
                }
                Ok(Some(TenantModuleOverrideSnapshot {
                    module_slug: row.try_get("", "module_slug").map_err(database_error)?,
                    enabled: row.try_get("", "enabled").map_err(database_error)?,
                    settings: row.try_get("", "settings").map_err(database_error)?,
                }))
            })
            .collect::<Result<Vec<_>, ModuleLifecycleDbWriterError>>()?;
        Ok(snapshots.into_iter().flatten().collect())
    }

    /// Returns browser-safe projections for overrides in the serving native
    /// composition. Dormant settings remain stored but do not consume the limit.
    /// Override values and lifecycle revisions share one database snapshot.
    pub async fn static_tenant_module_views(
        &self,
        tenant_id: Uuid,
        limit: u32,
        installed_module_slugs: &BTreeSet<String>,
    ) -> Result<Vec<StaticTenantModuleView>, ModuleLifecycleDbWriterError> {
        let catalog = self.definition_catalog()?;
        let slugs = catalog
            .definitions()
            .filter(|definition| {
                installed_module_slugs.contains(&definition.slug)
                    && matches!(
                        &definition.source,
                        ModuleDefinitionSource::PlatformNative { .. }
                            | ModuleDefinitionSource::PromotedNative { .. }
                    )
            })
            .map(|definition| definition.slug.as_str())
            .collect::<Vec<_>>();
        self.static_tenant_module_projections(
            tenant_id,
            limit,
            TenantOverrideSelection::StaticSlugs(&slugs),
        )
        .await
    }

    /// Reads the exact static module in a tenant, including inherited state
    /// when the tenant has never recorded an override. This does not materialize
    /// an override or apply defaults to the settings document.
    pub async fn static_tenant_module_view(
        &self,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<StaticTenantModuleView, ModuleLifecycleDbWriterError> {
        self.static_tenant_module_projections(
            tenant_id,
            1,
            TenantOverrideSelection::Exact(module_slug),
        )
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| {
            ModuleLifecycleDbWriterError::Configuration(
                "missing scoped static module projection".to_owned(),
            )
        })
    }

    async fn static_tenant_module_projections(
        &self,
        tenant_id: Uuid,
        limit: u32,
        selection: TenantOverrideSelection<'_>,
    ) -> Result<Vec<StaticTenantModuleView>, ModuleLifecycleDbWriterError> {
        let exact_slug = match &selection {
            TenantOverrideSelection::Exact(slug) => Some(*slug),
            _ => None,
        };
        let tx = crate::backend::begin_snapshot_transaction(&self.db)
            .await
            .map_err(database_error)?;
        let mut overrides = self
            .tenant_override_snapshots_on(&tx, tenant_id, limit, selection)
            .await?;
        if let Some(module_slug) = exact_slug
            && overrides.is_empty()
        {
            overrides.push(TenantModuleOverrideSnapshot {
                module_slug: module_slug.to_owned(),
                enabled: None,
                settings: serde_json::json!({}),
            });
        }
        let lifecycle_revisions = self
            .static_lifecycle_snapshots_on(
                &tx,
                tenant_id,
                overrides.iter().map(|module| module.module_slug.clone()),
            )
            .await?;
        tx.commit().await.map_err(database_error)?;
        let catalog = self.definition_catalog()?;
        project_static_tenant_module_views(overrides, &lifecycle_revisions, &|module_slug| {
            catalog.get(module_slug).map(|definition| {
                definition.kind == ModuleDefinitionKind::Core
                    || self
                        .default_enabled_modules
                        .iter()
                        .any(|slug| slug == module_slug)
            })
        })
    }

    /// Resolves the explainable, revisioned availability policy from the exact
    /// owner catalog, platform defaults, tenant overrides, and artifact runtime
    /// evidence used by writes.
    pub async fn effective_policy(
        &self,
        tenant_id: Uuid,
    ) -> Result<ModuleEffectivePolicy, ModuleLifecycleDbWriterError> {
        self.effective_policy_with_context(tenant_id, None).await
    }

    /// Uncached serving policy for the mixed native/artifact composition.
    /// Only owner-selected active installations contribute definitions and
    /// activation intent. A native slug collision is an invariant error,
    /// never an artifact override of a compiled implementation.
    ///
    /// The host supplies support from its actual composed executor registry,
    /// not a caller or artifact assertion. Node readiness is checked by the
    /// host against the resulting policy revision, separately from support.
    pub async fn artifact_serving_policy(
        &self,
        tenant_id: Uuid,
        supported_payload_kinds: &[crate::ArtifactPayloadKind],
    ) -> Result<ModuleEffectivePolicy, ModuleLifecycleDbWriterError> {
        self.artifact_serving_policy_for_context(tenant_id, supported_payload_kinds, None)
            .await
    }

    /// Evaluate contextual inputs against the same mixed artifact catalog.
    /// The host is responsible for capturing and fencing the owner evidence.
    pub async fn artifact_serving_policy_for_context(
        &self,
        tenant_id: Uuid,
        supported_payload_kinds: &[crate::ArtifactPayloadKind],
        maintenance: Option<ModuleEffectivePolicyMaintenanceInput>,
    ) -> Result<ModuleEffectivePolicy, ModuleLifecycleDbWriterError> {
        let installations = SeaOrmArtifactInstallationStore::with_infrastructure(
            self.db.clone(),
            self.infrastructure.clone(),
        );
        let artifacts = installations
            .list_active_for_tenant(tenant_id)
            .await
            .map_err(database_error)?;
        let mut catalog = (*self.definition_catalog()?).clone();
        let mut defaults = self.default_enabled_modules.clone();
        for artifact in &artifacts {
            catalog
                .insert(crate::ModuleDefinition::from_artifact_descriptor(
                    &artifact.descriptor,
                ))
                .map_err(ModuleLifecycleDbWriterError::Definition)?;
            // The active, tenant-enabled selection is the dynamic owner
            // intent. Explicit tenant overrides can still deny it.
            defaults.push(artifact.release.slug.clone());
        }
        let mut inputs = Vec::with_capacity(artifacts.len());
        for artifact in artifacts {
            let supported = supported_payload_kinds.contains(&artifact.descriptor.payload_kind);
            inputs.push(
                self.runtime_policy_input_for_artifact(artifact, tenant_id, supported)
                    .await?,
            );
        }
        let tenant = load_tenant_policy_inputs(&self.db, tenant_id).await?;
        ModuleEffectivePolicyQuery::new_with_context(
            &catalog,
            defaults,
            tenant.overrides,
            inputs,
            maintenance,
        )
        .with_grant_denials(tenant.denied_native)
        .with_corequisites(self.co_requisites.iter().cloned())
        .execute()
        .map_err(ModuleLifecycleDbWriterError::Policy)
    }

    /// Resolves availability from an operational maintenance snapshot. The
    /// snapshot blocks serving without rewriting tenant enablement intent.
    pub async fn effective_policy_for_maintenance(
        &self,
        tenant_id: Uuid,
        maintenance: ModuleEffectivePolicyMaintenanceInput,
    ) -> Result<ModuleEffectivePolicy, ModuleLifecycleDbWriterError> {
        self.effective_policy_for_context(tenant_id, Some(maintenance))
            .await
    }

    /// Resolves availability from the maintenance owner input, without altering tenant intent.
    pub async fn effective_policy_for_context(
        &self,
        tenant_id: Uuid,
        maintenance: Option<ModuleEffectivePolicyMaintenanceInput>,
    ) -> Result<ModuleEffectivePolicy, ModuleLifecycleDbWriterError> {
        self.effective_policy_with_context(tenant_id, maintenance)
            .await
    }

    async fn effective_policy_with_context(
        &self,
        tenant_id: Uuid,
        maintenance: Option<ModuleEffectivePolicyMaintenanceInput>,
    ) -> Result<ModuleEffectivePolicy, ModuleLifecycleDbWriterError> {
        let catalog = self.definition_catalog()?;
        let runtime_inputs = self.runtime_policy_inputs(&catalog, tenant_id).await?;
        let tenant = load_tenant_policy_inputs(&self.db, tenant_id).await?;
        ModuleEffectivePolicyQuery::new_with_context(
            &catalog,
            self.default_enabled_modules.iter().cloned(),
            tenant.overrides,
            runtime_inputs,
            maintenance,
        )
        .with_grant_denials(tenant.denied_native)
        .with_corequisites(self.co_requisites.iter().cloned())
        .execute()
        .map_err(ModuleLifecycleDbWriterError::Policy)
    }

    async fn effective_policy_from_overrides(
        &self,
        catalog: &ModuleDefinitionCatalog,
        tenant: TenantModulePolicyInputs,
        runtime_inputs: &[ModuleEffectivePolicyRuntimeInput],
    ) -> Result<ModuleEffectivePolicy, ModuleLifecycleDbWriterError> {
        ModuleEffectivePolicyQuery::new_with_context(
            catalog,
            self.default_enabled_modules.iter().cloned(),
            tenant.overrides,
            runtime_inputs.iter().cloned(),
            None,
        )
        .with_grant_denials(tenant.denied_native)
        .with_corequisites(self.co_requisites.iter().cloned())
        .execute()
        .map_err(ModuleLifecycleDbWriterError::Policy)
    }

    async fn ordering_policy_from_overrides(
        &self,
        catalog: &ModuleDefinitionCatalog,
        tenant: TenantModulePolicyInputs,
        runtime_inputs: &[ModuleEffectivePolicyRuntimeInput],
    ) -> Result<ModuleEffectivePolicy, ModuleLifecycleDbWriterError> {
        ModuleEffectivePolicyQuery::new_with_context(
            catalog,
            self.default_enabled_modules.iter().cloned(),
            tenant.overrides,
            runtime_inputs.iter().cloned(),
            None,
        )
        .with_grant_denials(tenant.denied_native)
        .execute()
        .map_err(ModuleLifecycleDbWriterError::Policy)
    }

    async fn runtime_policy_inputs(
        &self,
        catalog: &ModuleDefinitionCatalog,
        tenant_id: Uuid,
    ) -> Result<Vec<ModuleEffectivePolicyRuntimeInput>, ModuleLifecycleDbWriterError> {
        let installations = SeaOrmArtifactInstallationStore::with_infrastructure(
            self.db.clone(),
            self.infrastructure.clone(),
        );
        // Resolve every artifact definition's active installation in one
        // batched owner query (one transaction/RLS scope per policy
        // resolve) instead of one transaction per module.
        let artifact_definitions = catalog
            .definitions()
            .filter_map(|definition| match &definition.source {
                ModuleDefinitionSource::Artifact { release } => Some((definition, release)),
                ModuleDefinitionSource::PlatformNative { .. }
                | ModuleDefinitionSource::PromotedNative { .. } => None,
            })
            .collect::<Vec<_>>();
        let releases = artifact_definitions
            .iter()
            .map(|(_, release)| (*release).clone())
            .collect::<Vec<_>>();
        let resolved_installations = installations
            .resolve_active_many(&releases, tenant_id)
            .await
            .map_err(database_error)?;
        let mut inputs = Vec::new();
        for ((definition, _release), resolved) in
            artifact_definitions.into_iter().zip(resolved_installations)
        {
            // Only genuine absence is a policy fact. Storage failures and
            // corrupt stored installations must fail the whole resolve:
            // degrading them into "not installed" would publish (and cache)
            // a plausible-looking disabled policy for an infrastructure
            // problem.
            let artifact = match resolved {
                Ok(artifact) => artifact,
                Err(
                    ArtifactInstallationResolveError::Unavailable
                    | ArtifactInstallationResolveError::NotActiveSelection,
                ) => {
                    inputs.push(ModuleEffectivePolicyRuntimeInput {
                        module_slug: definition.slug.clone(),
                        installation: None,
                        capability_policy_revision: None,
                        executor_available: false,
                        security: None,
                    });
                    continue;
                }
                Err(error) => return Err(database_error(error)),
            };
            let executor_available = self.artifact_executor.is_some_and(|executor| {
                executor.supports_payload_kind(artifact.descriptor.payload_kind)
            });
            inputs.push(
                self.runtime_policy_input_for_artifact(artifact, tenant_id, executor_available)
                    .await?,
            );
        }
        Ok(inputs)
    }

    /// Canonical capability/security evidence shared by lifecycle and serving
    /// policy; absence is a denial fact, storage failure is not absence.
    async fn runtime_policy_input_for_artifact(
        &self,
        artifact: crate::InstalledModuleArtifact,
        tenant_id: Uuid,
        executor_available: bool,
    ) -> Result<ModuleEffectivePolicyRuntimeInput, ModuleLifecycleDbWriterError> {
        let policies = SeaOrmArtifactSandboxPolicyResolver::new(self.db.clone());
        let security = SeaOrmModuleArtifactSecurityResolver::new(self.db.clone());
        // The sandbox resolver itself enforces that the stored capability
        // grant revision matches the installation's, so `Ok` implies the
        // effective revision is the artifact's. Absence/mismatch are
        // policy states; storage and invariant failures propagate.
        let capability_policy_revision =
            match ArtifactSandboxPolicyResolver::resolve(&policies, &artifact, tenant_id).await {
                Ok(_) => Some(artifact.capability_grant_revision),
                Err(
                    ArtifactSandboxPolicyResolveError::Unavailable
                    | ArtifactSandboxPolicyResolveError::RevisionMismatch,
                ) => None,
                Err(error) => return Err(database_error(error)),
            };
        // The security resolver returns an explicit `Clear` snapshot when
        // no security row exists, so every `Err` is a genuine storage or
        // validation failure and must propagate instead of silently
        // downgrading the module to a policy denial.
        let security = Some(security.resolve(&artifact.release).await?);
        Ok(ModuleEffectivePolicyRuntimeInput {
            module_slug: artifact.release.slug.clone(),
            installation: Some(ModuleEffectivePolicyInstallationFact {
                installation_id: artifact.installation_id,
                scope: artifact.scope,
                release_digest: artifact.release.digest,
                payload_kind: artifact.descriptor.payload_kind,
                dependency_graph_revision: artifact.dependency_lock.graph_revision,
                dependency_graph_digest: artifact.dependency_lock.graph_digest,
                capability_grant_revision: artifact.capability_grant_revision,
            }),
            capability_policy_revision,
            executor_available,
            security,
        })
    }

    async fn recovery_policy_context(
        &self,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<
        (
            Arc<ModuleDefinitionCatalog>,
            Option<bool>,
            HashSet<String>,
            serde_json::Value,
        ),
        ModuleLifecycleDbWriterError,
    > {
        let catalog = self.definition_catalog()?;
        let overrides = load_tenant_policy_inputs(&self.db, tenant_id).await?;
        let current_override_enabled = override_enabled(&overrides.overrides, module_slug);
        let runtime_inputs = self.runtime_policy_inputs(&catalog, tenant_id).await?;
        let current_policy = self
            .effective_policy_from_overrides(&catalog, overrides, &runtime_inputs)
            .await?;
        let current_settings = self.settings(tenant_id, module_slug).await?;
        Ok((
            catalog,
            current_override_enabled,
            current_policy.into_enabled_modules(),
            current_settings,
        ))
    }

    async fn override_execution_context(
        &self,
        tenant_id: Uuid,
        module_slug: &str,
        requested_override_enabled: Option<bool>,
    ) -> Result<
        (
            Arc<ModuleDefinitionCatalog>,
            HashSet<String>,
            HashSet<String>,
            Option<bool>,
            serde_json::Value,
            Option<ModulePolicyRevisionTransition>,
        ),
        ModuleLifecycleDbWriterError,
    > {
        for _attempt in 0..MAX_POLICY_EXECUTION_CONTEXT_ATTEMPTS {
            // Observe the exact durable cursor state before deriving the
            // policy snapshot. The derivation below reads tenant overrides
            // and runtime evidence without holding the cursor lock, so the
            // pre-derivation state is the only safe expected state for a
            // later resync: if another slug's command advances the shared
            // tenant cursor in between, the resync conflicts and the whole
            // derivation is retried instead of resyncing an older snapshot
            // over the newer cursor. The observation error is deferred so a
            // command that turns out to need no policy transition does not
            // fail on cursor state it never uses.
            let policy_consumer = SeaOrmModulePolicyRevisionConsumer::new(self.db.clone());
            let observed_cursor = policy_consumer
                .cursor_state(tenant_id, "module.lifecycle")
                .await;
            let catalog = self.definition_catalog()?;
            let overrides = load_tenant_policy_inputs(&self.db, tenant_id).await?;
            let previous_override_enabled = override_enabled(&overrides.overrides, module_slug);
            // Runtime evidence is resolved once and shared by every policy
            // projection in this context; resolving per projection would repeat
            // the installation/sandbox/security queries and could observe
            // different evidence within one command.
            let runtime_inputs = self.runtime_policy_inputs(&catalog, tenant_id).await?;
            let current_policy = self
                .effective_policy_from_overrides(&catalog, overrides.clone(), &runtime_inputs)
                .await?;
            let ordering_policy = self
                .ordering_policy_from_overrides(&catalog, overrides.clone(), &runtime_inputs)
                .await?;
            let mut next_overrides = overrides;
            match requested_override_enabled {
                Some(enabled) => {
                    if let Some(override_value) = next_overrides
                        .overrides
                        .iter_mut()
                        .find(|value| value.module_slug == module_slug)
                    {
                        override_value.enabled = enabled;
                    } else {
                        next_overrides.overrides.push(TenantModuleOverride {
                            module_slug: module_slug.to_string(),
                            enabled,
                        });
                    }
                }
                None => next_overrides
                    .overrides
                    .retain(|value| value.module_slug != module_slug),
            }
            let next_policy = self
                .effective_policy_from_overrides(&catalog, next_overrides, &runtime_inputs)
                .await?;
            let policy_transition = if current_policy.policy_revision()
                != next_policy.policy_revision()
            {
                let observed_cursor = observed_cursor.map_err(|error| {
                    ModuleLifecycleDbWriterError::PolicyTransition(error.to_string())
                })?;
                let current_revision = current_policy.policy_revision().to_string();
                // The current policy is a full owner snapshot. Repair a
                // bootstrapped-or-drifted cursor through the explicit
                // expected-state resync before deriving a transition.
                // The resync runs even when the observed revision already
                // matches the snapshot: with an unchanged revision it is
                // a no-op that still proves the durable cursor is exactly
                // the state observed before derivation.
                let cursor_state = match policy_consumer
                    .resync_if_current(
                        tenant_id,
                        "module.lifecycle",
                        &observed_cursor,
                        &current_revision,
                    )
                    .await
                {
                    Ok(cursor_state) => cursor_state,
                    Err(ModulePolicyRevisionConsumerError::CursorStateConflict { .. }) => continue,
                    Err(error) => {
                        return Err(ModuleLifecycleDbWriterError::PolicyTransition(
                            error.to_string(),
                        ));
                    }
                };
                Some(ModulePolicyRevisionTransition {
                    previous_revision: cursor_state.current_revision,
                    next_revision: next_policy.policy_revision().to_string(),
                })
            } else {
                None
            };
            let current_settings = self.settings(tenant_id, module_slug).await?;
            return Ok((
                catalog,
                current_policy.into_enabled_modules(),
                ordering_policy.into_enabled_modules(),
                previous_override_enabled,
                current_settings,
                policy_transition,
            ));
        }
        Err(ModuleLifecycleDbWriterError::PolicyTransition(
            "module lifecycle policy cursor changed repeatedly while deriving the \
             execution context; retry the command"
                .to_string(),
        ))
    }

    fn definition_catalog(
        &self,
    ) -> Result<Arc<ModuleDefinitionCatalog>, ModuleLifecycleDbWriterError> {
        if let Some(catalog) = &self.catalog {
            return Ok(Arc::clone(catalog));
        }
        if let Some(catalog) = self.registry_catalog.get() {
            return Ok(Arc::clone(catalog));
        }
        let catalog = Arc::new(
            ModuleDefinitionCatalog::from_static_registry(self.static_registry.ok_or_else(
                || {
                    ModuleLifecycleDbWriterError::Configuration(
                        "static lifecycle writer has no module registry".into(),
                    )
                },
            )?)
            .map_err(ModuleLifecycleDbWriterError::Definition)?,
        );
        // A concurrent winner is equally valid: the registry-built catalog
        // is deterministic, so either instance is interchangeable.
        Ok(Arc::clone(self.registry_catalog.get_or_init(|| catalog)))
    }

    #[cfg(test)]
    async fn overrides(
        &self,
        tenant_id: Uuid,
    ) -> Result<Vec<TenantModuleOverride>, ModuleLifecycleDbWriterError> {
        crate::policy_revision_consumer::load_tenant_overrides(&self.db, tenant_id).await
    }

    async fn settings(
        &self,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<serde_json::Value, ModuleLifecycleDbWriterError> {
        let catalog = self.definition_catalog()?;
        let definition = catalog
            .get(module_slug)
            .ok_or_else(|| ModuleLifecycleDbWriterError::UnknownModule(module_slug.to_string()))?;
        if matches!(&definition.source, ModuleDefinitionSource::Artifact { .. }) {
            return artifact_settings::load(&self.db, tenant_id, module_slug)
                .await
                .map_err(|error| map_artifact_settings_error(module_slug, error));
        }
        Ok(
            crate::DatabaseStaticModuleSettingsReader::new(self.db.clone())
                .settings(tenant_id, module_slug)
                .await
                .map_err(|error| {
                    if error.kind == rustok_api::PortErrorKind::InvariantViolation {
                        ModuleLifecycleDbWriterError::Configuration(error.to_string())
                    } else {
                        database_error(error)
                    }
                })?
                .map(|snapshot| snapshot.settings)
                .unwrap_or_else(|| serde_json::json!({})),
        )
    }
}

fn project_static_tenant_module_views(
    overrides: Vec<TenantModuleOverrideSnapshot>,
    lifecycle_revisions: &BTreeMap<String, StaticTenantLifecycleSnapshot>,
    platform_default_enabled: &dyn Fn(&str) -> Option<bool>,
) -> Result<Vec<StaticTenantModuleView>, ModuleLifecycleDbWriterError> {
    overrides
        .into_iter()
        .map(|module| {
            let revision = lifecycle_revisions
                .get(&module.module_slug)
                .ok_or_else(|| {
                    ModuleLifecycleDbWriterError::Configuration(format!(
                        "missing static lifecycle revision for `{}`",
                        module.module_slug
                    ))
                })?
                .revision;
            // The browser projection presents tenant intent, falling back
            // to the platform default for a selected static definition.
            // Effective availability is resolved separately.
            let enabled = match module.enabled {
                Some(enabled) => enabled,
                None => platform_default_enabled(&module.module_slug).ok_or_else(|| {
                    ModuleLifecycleDbWriterError::Configuration(format!(
                        "cannot resolve the platform default for unknown module `{}`",
                        module.module_slug
                    ))
                })?,
            };
            Ok(StaticTenantModuleView {
                module_slug: module.module_slug,
                enabled,
                settings: module.settings.to_string(),
                revision: i64::try_from(revision).map_err(|_| {
                    ModuleLifecycleDbWriterError::Configuration(
                        "static module lifecycle revision exceeds the browser-safe range"
                            .to_string(),
                    )
                })?,
            })
        })
        .collect()
}

fn validate_recovery_command(
    command: &ModuleLifecycleRecoveryCommand,
) -> Result<(), ModuleLifecycleDbWriterError> {
    if command.tenant_id.is_nil()
        || command.operation_id.is_nil()
        || command.context.tenant_id != Some(command.tenant_id)
    {
        return Err(ModuleLifecycleDbWriterError::Recovery(
            ModuleOperationRecoveryError::InvalidCommandIdentity,
        ));
    }
    command.context.validate().map_err(|error| {
        ModuleLifecycleDbWriterError::Recovery(ModuleOperationRecoveryError::InvalidCommandContext(
            error,
        ))
    })?;
    Ok(())
}

fn is_grantable_native(definition: &crate::ModuleDefinition) -> bool {
    definition.kind == ModuleDefinitionKind::Optional
        && !matches!(definition.source, ModuleDefinitionSource::Artifact { .. })
}

fn grant_unavailable(error: impl std::fmt::Display) -> PortError {
    tracing::warn!(%error, "Native module grant operation unavailable");
    PortError::unavailable(
        "modules.native_grant_unavailable",
        "Native module grant operation unavailable",
    )
}

fn override_enabled(overrides: &[TenantModuleOverride], module_slug: &str) -> Option<bool> {
    overrides
        .iter()
        .find(|value| value.module_slug == module_slug)
        .map(|value| value.enabled)
}

#[derive(Debug, Error)]
pub enum ModuleLifecycleDbWriterError {
    #[error("module lifecycle persistence failed: {0}")]
    Database(String),
    #[error("module lifecycle writer configuration is invalid: {0}")]
    Configuration(String),
    #[error(transparent)]
    Lifecycle(#[from] ModuleLifecycleExecutionError),
    #[error(transparent)]
    Definition(#[from] ModuleDefinitionError),
    #[error(transparent)]
    Policy(#[from] ModuleEffectivePolicyError),
    #[error("module effective-policy transition could not be prepared: {0}")]
    PolicyTransition(String),
    #[error("module settings changed since the reviewed snapshot")]
    SettingsSnapshotConflict,
    #[error("module settings command is invalid: {0}")]
    InvalidSettingsCommand(String),
    #[error("tenant module override query requires a tenant and a limit between 1 and 1000")]
    InvalidTenantOverrideQuery,
    #[error(transparent)]
    Recovery(#[from] ModuleOperationRecoveryError),
    #[error("module `{0}` is not part of the active definition catalog")]
    UnknownModule(String),
    #[error("artifact settings for module `{module_slug}` are invalid: {reason}")]
    ArtifactSettings {
        module_slug: String,
        reason: &'static str,
    },
    #[error(transparent)]
    Settings(#[from] ModuleOperationStoreError),
    #[error(transparent)]
    Security(#[from] ModuleArtifactSecurityError),
    #[error(transparent)]
    OperationReceipt(PortError),
}

fn static_settings_receipt_error(error: &ModuleLifecycleDbWriterError) -> PortError {
    match error {
        ModuleLifecycleDbWriterError::Database(_)
        | ModuleLifecycleDbWriterError::Settings(ModuleOperationStoreError::Database(_))
        | ModuleLifecycleDbWriterError::Lifecycle(ModuleLifecycleExecutionError::Persistence(_)) => {
            PortError::unavailable(
                "modules.static_lifecycle_settings_unavailable",
                error.to_string(),
            )
        }
        ModuleLifecycleDbWriterError::OperationReceipt(receipt_error)
            if receipt_error.retryable =>
        {
            receipt_error.clone()
        }
        ModuleLifecycleDbWriterError::SettingsSnapshotConflict => PortError::conflict(
            "modules.static_lifecycle_settings_snapshot_conflict",
            error.to_string(),
        ),
        ModuleLifecycleDbWriterError::InvalidSettingsCommand(_) => PortError::validation(
            "modules.static_lifecycle_settings_invalid",
            error.to_string(),
        ),
        ModuleLifecycleDbWriterError::Settings(ModuleOperationStoreError::ModuleNotEnabled(_)) => {
            PortError::validation(
                "modules.static_lifecycle_settings_module_disabled",
                error.to_string(),
            )
        }
        ModuleLifecycleDbWriterError::Lifecycle(
            ModuleLifecycleExecutionError::RevisionConflict { .. },
        ) => PortError::conflict(
            "modules.static_lifecycle_revision_conflict",
            error.to_string(),
        ),
        ModuleLifecycleDbWriterError::Lifecycle(
            ModuleLifecycleExecutionError::OperationInProgress { .. },
        ) => PortError::conflict(
            "modules.static_lifecycle_operation_in_progress",
            error.to_string(),
        ),
        _ => PortError::invariant_violation(
            "modules.static_lifecycle_settings_failed",
            error.to_string(),
        ),
    }
}

fn map_idempotency_command_error(error: ModuleOperationStoreError) -> ModuleLifecycleDbWriterError {
    match error {
        ModuleOperationStoreError::IdempotencyConflict => ModuleLifecycleDbWriterError::Lifecycle(
            ModuleLifecycleExecutionError::IdempotencyConflict,
        ),
        error => ModuleLifecycleDbWriterError::Lifecycle(
            ModuleLifecycleExecutionError::Persistence(error.to_string()),
        ),
    }
}

fn map_settings_transition_fence_error(
    error: crate::settings_transition_fence::SettingsTransitionFenceError,
) -> ModuleLifecycleDbWriterError {
    match error {
        crate::settings_transition_fence::SettingsTransitionFenceError::TransitionInProgress => {
            ModuleLifecycleDbWriterError::InvalidSettingsCommand(error.to_string())
        }
        crate::settings_transition_fence::SettingsTransitionFenceError::DistributionRolloutInProgress => {
            ModuleLifecycleDbWriterError::OperationReceipt(crate::settings_transition_fence::distribution_rollout_error())
        }
        crate::settings_transition_fence::SettingsTransitionFenceError::Database(message) => {
            ModuleLifecycleDbWriterError::Database(message)
        }
    }
}

fn map_settings_claim_error(
    error: crate::settings_claim::SettingsClaimError,
) -> ModuleLifecycleDbWriterError {
    match error {
        crate::settings_claim::SettingsClaimError::Receipt(error) => {
            ModuleLifecycleDbWriterError::OperationReceipt(error)
        }
        crate::settings_claim::SettingsClaimError::Owner(error) => {
            map_static_lifecycle_settings_error(error)
        }
        crate::settings_claim::SettingsClaimError::Database(error) => {
            ModuleLifecycleDbWriterError::Database(error)
        }
    }
}

fn map_static_lifecycle_settings_error(
    error: StaticTenantLifecycleStoreError,
) -> ModuleLifecycleDbWriterError {
    match error {
        StaticTenantLifecycleStoreError::RevisionConflict {
            module_slug,
            expected,
            current,
        } => ModuleLifecycleDbWriterError::Lifecycle(
            ModuleLifecycleExecutionError::RevisionConflict {
                module_slug,
                expected,
                current,
            },
        ),
        StaticTenantLifecycleStoreError::OperationInProgress { module_slug } => {
            ModuleLifecycleDbWriterError::Lifecycle(
                ModuleLifecycleExecutionError::OperationInProgress { module_slug },
            )
        }
        StaticTenantLifecycleStoreError::Database(message) => {
            ModuleLifecycleDbWriterError::Database(message)
        }
        error @ (StaticTenantLifecycleStoreError::RevisionOverflow(_)
        | StaticTenantLifecycleStoreError::InconsistentState(_)) => {
            ModuleLifecycleDbWriterError::Configuration(error.to_string())
        }
    }
}

fn validate_settings_command(
    command: &ModuleLifecycleSettingsCommand,
) -> Result<(), ModuleLifecycleDbWriterError> {
    if command.tenant_id.is_nil()
        || command.context.tenant_id != Some(command.tenant_id)
        || !is_valid_module_slug(&command.module_slug)
    {
        return Err(ModuleLifecycleDbWriterError::Lifecycle(
            ModuleLifecycleExecutionError::InvalidCommandIdentity,
        ));
    }
    command.context.validate().map_err(|error| {
        ModuleLifecycleDbWriterError::Lifecycle(
            ModuleLifecycleExecutionError::InvalidCommandContext(error),
        )
    })?;
    if !command.settings.is_object() {
        return Err(ModuleLifecycleDbWriterError::InvalidSettingsCommand(
            "settings must be a JSON object".to_string(),
        ));
    }
    if command
        .expected_settings
        .as_ref()
        .is_some_and(|expected| !expected.is_object())
    {
        return Err(ModuleLifecycleDbWriterError::InvalidSettingsCommand(
            "expected settings must be a JSON object".to_string(),
        ));
    }
    // A one-sided snapshot expectation must never be silently dropped:
    // either the caller fences on the complete reviewed snapshot
    // (effective enabled + settings) or on the aggregate revision alone.
    if command.expected_enabled.is_some() != command.expected_settings.is_some() {
        return Err(ModuleLifecycleDbWriterError::InvalidSettingsCommand(
            "expected_enabled and expected_settings must be supplied together".to_string(),
        ));
    }
    Ok(())
}

fn database_error(error: impl std::fmt::Display) -> ModuleLifecycleDbWriterError {
    ModuleLifecycleDbWriterError::Database(error.to_string())
}

fn settings_schema_evidence_unavailable() -> ModuleLifecycleDbWriterError {
    ModuleLifecycleDbWriterError::OperationReceipt(PortError::unavailable(
        "modules.static_settings_schema_unavailable",
        "the applicable static settings schema is unavailable",
    ))
}

fn decode_static_settings_receipt(
    value: serde_json::Value,
) -> Result<ModuleLifecycleSettingsResult, ModuleLifecycleDbWriterError> {
    serde_json::from_value(value).map_err(|error| {
        ModuleLifecycleDbWriterError::OperationReceipt(PortError::invariant_violation(
            "modules.static_lifecycle_settings_receipt_corrupt",
            error.to_string(),
        ))
    })
}

fn map_artifact_settings_error(
    module_slug: &str,
    error: ArtifactSettingsStoreError,
) -> ModuleLifecycleDbWriterError {
    match error {
        ArtifactSettingsStoreError::Database(error) => {
            ModuleLifecycleDbWriterError::Database(error)
        }
        ArtifactSettingsStoreError::InvalidIdentity => {
            ModuleLifecycleDbWriterError::ArtifactSettings {
                module_slug: module_slug.to_string(),
                reason: "artifact settings require a non-nil tenant and canonical module slug",
            }
        }
        ArtifactSettingsStoreError::InvalidValue => {
            ModuleLifecycleDbWriterError::ArtifactSettings {
                module_slug: module_slug.to_string(),
                reason: "artifact settings must be a JSON object",
            }
        }
        ArtifactSettingsStoreError::InstallationUnavailable => {
            ModuleLifecycleDbWriterError::ArtifactSettings {
                module_slug: module_slug.to_string(),
                reason: "no active admitted artifact installation is available",
            }
        }
        ArtifactSettingsStoreError::AmbiguousInstallation => {
            ModuleLifecycleDbWriterError::ArtifactSettings {
                module_slug: module_slug.to_string(),
                reason: "active admitted artifact installation is ambiguous",
            }
        }
        ArtifactSettingsStoreError::InvalidInstallation => {
            ModuleLifecycleDbWriterError::ArtifactSettings {
                module_slug: module_slug.to_string(),
                reason: "active admitted artifact installation metadata is invalid",
            }
        }
        ArtifactSettingsStoreError::MissingSchema => {
            ModuleLifecycleDbWriterError::ArtifactSettings {
                module_slug: module_slug.to_string(),
                reason: "active artifact does not declare a settings schema",
            }
        }
        ArtifactSettingsStoreError::SchemaViolation => {
            ModuleLifecycleDbWriterError::ArtifactSettings {
                module_slug: module_slug.to_string(),
                reason: "artifact settings do not satisfy the admitted schema",
            }
        }
        ArtifactSettingsStoreError::ValidatorUnavailable => {
            ModuleLifecycleDbWriterError::ArtifactSettings {
                module_slug: module_slug.to_string(),
                reason: "artifact settings validator is unavailable",
            }
        }
        ArtifactSettingsStoreError::SchemaMismatch => {
            ModuleLifecycleDbWriterError::ArtifactSettings {
                module_slug: module_slug.to_string(),
                reason: "artifact settings instance schema does not match the active installation",
            }
        }
        ArtifactSettingsStoreError::Tombstoned => ModuleLifecycleDbWriterError::ArtifactSettings {
            module_slug: module_slug.to_string(),
            reason: "artifact settings instance was purged and requires an explicit recovery restore",
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::TransactionTrait;

    struct SettingsTestModule;

    impl rustok_core::MigrationSource for SettingsTestModule {
        fn migrations(&self) -> Vec<Box<dyn sea_orm_migration::MigrationTrait>> {
            vec![]
        }
    }

    #[async_trait::async_trait]
    impl rustok_core::RusToKModule for SettingsTestModule {
        fn slug(&self) -> &'static str {
            "forum"
        }
        fn name(&self) -> &'static str {
            "Forum"
        }
        fn description(&self) -> &'static str {
            "Settings fixture"
        }
        fn version(&self) -> &'static str {
            "0.1.0"
        }
    }

    struct ConnectorProjectionFixture;

    impl rustok_core::MigrationSource for ConnectorProjectionFixture {
        fn migrations(&self) -> Vec<Box<dyn sea_orm_migration::MigrationTrait>> {
            vec![]
        }
    }

    #[async_trait::async_trait]
    impl rustok_core::RusToKModule for ConnectorProjectionFixture {
        fn slug(&self) -> &'static str {
            "ai_blog_connector"
        }
        fn name(&self) -> &'static str {
            "AI Blog Connector"
        }
        fn description(&self) -> &'static str {
            "Dormant settings fixture"
        }
        fn version(&self) -> &'static str {
            "0.1.0"
        }
    }

    fn allow_native_grant(
        _: &sea_orm::DatabaseTransaction,
    ) -> BoxFuture<'_, Result<(), PortError>> {
        Box::pin(async { Ok(()) })
    }

    fn settle_native_grant(
        tx: &sea_orm::DatabaseTransaction,
        (): (),
    ) -> BoxFuture<'_, Result<(), PortError>> {
        allow_native_grant(tx)
    }

    async fn verify_native_grant_revocation(db: DatabaseConnection, root: Uuid, customer: Uuid) {
        use sea_orm_migration::SchemaManager;

        let manager = SchemaManager::new(&db);
        db.execute_unprepared(
            "CREATE TABLE module_artifact_activation_locks (
                scope_kind TEXT NOT NULL, scope_tenant_key TEXT NOT NULL, slug TEXT NOT NULL,
                PRIMARY KEY (scope_kind, scope_tenant_key, slug)
            )",
        )
        .await
        .unwrap();
        for migration in crate::migrations::migrations() {
            if matches!(
                migration.name(),
                "m20250101_000060_create_tenant_modules"
                    | "m20260722_000037_policy_revision_cursors"
                    | "m20260902_000046_module_transition_and_retention_tables"
                    | "m20261021_000054_static_lifecycle_claim_lease"
                    | "m20261027_000080_policy_revision_cursor_sequences"
                    | "m20261117_000093_settings_claim_fences"
                    | "m20261127_000104_lifecycle_cursor_integrity"
                    | "m20261127_000105_static_intent_authority_generation"
            ) {
                let tx = db.begin().await.unwrap();
                migration.up(&SchemaManager::new(&tx)).await.unwrap();
                tx.commit().await.unwrap();
            }
        }
        let backend = SupportedBackend::new(db.get_database_backend()).unwrap();
        for tenant_id in [root, customer] {
            crate::recovery::apply_tenant_override_enabled(&db, tenant_id, "forum", Some(true))
                .await
                .unwrap();
        }
        let migration = crate::migrations::migrations()
            .into_iter()
            .find(|migration| migration.name() == "m20261225_000354_native_module_grants")
            .unwrap();
        migration.up(&manager).await.unwrap();

        let registry = ModuleRegistry::new().register(SettingsTestModule);
        let writer = ModuleLifecycleDbWriter::new(db.clone(), &registry, vec![]);
        let observer = SeaOrmModulePolicyRevisionConsumer::new(db.clone());
        let baseline = writer.effective_policy(root).await.unwrap();
        let unaffected = writer.effective_policy(customer).await.unwrap();
        assert!(baseline.contains("forum") && unaffected.contains("forum"));
        let initial_generation = observer
            .observe_static_intent_generation(root)
            .await
            .unwrap();
        let customer_generation = observer
            .observe_static_intent_generation(customer)
            .await
            .unwrap();

        let command = NativeModuleGrantCommand {
            acting_tenant_id: root,
            module_slug: "forum".into(),
            allowed: false,
            expected_revision: 0,
            context: ModuleCommandContext {
                actor_id: Uuid::new_v4(),
                tenant_id: Some(root),
                trace_id: "native-grant-fixture".into(),
                idempotency_key: Uuid::new_v4(),
                correlation_id: Uuid::new_v4(),
            },
        };
        let expired = writer
            .set_native_module_grant(command.clone(), allow_native_grant, |_, ()| {
                Box::pin(async {
                    Err(PortError::forbidden(
                        "tenant.root_authority_required",
                        "Root session expired",
                    )
                    .with_retryable(true))
                })
            })
            .await
            .unwrap_err();
        assert_eq!(expired.kind, rustok_api::PortErrorKind::Forbidden);
        let rolled_back = writer.native_module_grant(root, "forum").await.unwrap();
        assert!(rolled_back.allowed);
        assert_eq!(rolled_back.revision, 0);

        let revoked = writer
            .set_native_module_grant(command.clone(), allow_native_grant, settle_native_grant)
            .await
            .unwrap();
        assert_eq!(revoked.revision, 1);
        assert!(!revoked.allowed);
        assert_eq!(
            writer.native_module_grant(root, "forum").await.unwrap(),
            revoked
        );
        let denied = writer.effective_policy(root).await.unwrap();
        assert!(!denied.contains("forum"));
        assert_ne!(denied.policy_revision(), baseline.policy_revision());
        assert_eq!(writer.effective_policy(customer).await.unwrap(), unaffected);
        assert!(
            !rustok_api::is_tenant_module_enabled(&db, root, "forum")
                .await
                .unwrap()
        );
        assert!(
            rustok_api::is_tenant_module_enabled(&db, customer, "forum")
                .await
                .unwrap()
        );
        assert_eq!(
            writer.tenant_override_snapshots(root, 10).await.unwrap()[0].enabled,
            Some(true),
        );
        assert_eq!(
            observer
                .observe_static_intent_generation(root)
                .await
                .unwrap(),
            initial_generation + 1
        );
        assert_eq!(
            observer
                .observe_static_intent_generation(customer)
                .await
                .unwrap(),
            customer_generation
        );
        let tx = db.begin().await.unwrap();
        let checked = observer
            .lock_and_resolve_static_policy_in_transaction(
                &tx,
                root,
                "native_grant_fixture",
                &registry,
                vec![],
            )
            .await
            .unwrap();
        tx.rollback().await.unwrap();
        assert_eq!(checked, denied);

        let definition = writer.definition_catalog().unwrap();
        assert!(matches!(
            crate::lifecycle_transition_fence::claim(
                &db,
                root,
                "forum",
                definition.get("forum").unwrap(),
                revoked.revision,
                Uuid::new_v4(),
                true,
                None,
            )
            .await,
            Err(crate::lifecycle_transition_fence::LifecycleAdmissionError::GrantDenied)
        ));
        assert!(matches!(
            writer
                .update_static_normalized_settings(ModuleLifecycleSettingsCommand {
                    tenant_id: root,
                    module_slug: "forum".into(),
                    settings: serde_json::json!({"value":1}),
                    expected_revision: revoked.revision,
                    expected_enabled: None,
                    expected_settings: None,
                    context: ModuleCommandContext {
                        idempotency_key: Uuid::new_v4(),
                        ..command.context.clone()
                    },
                })
                .await,
            Err(ModuleLifecycleDbWriterError::Settings(
                ModuleOperationStoreError::ModuleNotEnabled(_)
            ))
        ));

        let mut restore = command.clone();
        restore.allowed = true;
        assert!(
            writer
                .set_native_module_grant(restore.clone(), allow_native_grant, settle_native_grant)
                .await
                .is_err()
        );
        restore.context.idempotency_key = Uuid::new_v4();
        assert!(
            writer
                .set_native_module_grant(restore.clone(), allow_native_grant, settle_native_grant)
                .await
                .is_err(),
            "stale revision must conflict"
        );
        restore.context.idempotency_key = Uuid::new_v4();
        restore.expected_revision = revoked.revision;
        let restored = writer
            .set_native_module_grant(restore, allow_native_grant, settle_native_grant)
            .await
            .unwrap();
        assert_eq!(restored.revision, 2);
        assert_eq!(writer.effective_policy(root).await.unwrap(), baseline);
        assert_eq!(writer.effective_policy(customer).await.unwrap(), unaffected);
        let denied = writer
            .set_native_module_grant(
                command.clone(),
                |_| {
                    Box::pin(async {
                        Err(PortError::forbidden(
                            "tenant.root_authority_required",
                            "Root access revoked",
                        ))
                    })
                },
                settle_native_grant,
            )
            .await
            .unwrap_err();
        assert_eq!(denied.kind, rustok_api::PortErrorKind::Forbidden);
        assert_eq!(
            writer
                .set_native_module_grant(command, allow_native_grant, settle_native_grant)
                .await
                .unwrap(),
            revoked
        );
        let count: i64 = db
            .query_one_raw(Statement::from_string(
                backend.db_backend(),
                "SELECT COUNT(*) AS count FROM sys_events",
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "count")
            .unwrap();
        assert_eq!(count, 2);
    }

    #[tokio::test]
    async fn sqlite_native_grant_revocation_preserves_other_tenant_and_replays() {
        let root = Uuid::new_v4();
        let customer = Uuid::new_v4();
        let db = crate::settings_claim::sqlite_settings_receipt_fixture(&[root, customer]).await;
        verify_native_grant_revocation(db, root, customer).await;
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_native_grant_revocation_preserves_other_tenant_and_replays() {
        use sea_orm_migration::{MigrationTrait, SchemaManager};

        let url = std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap();
        let admin = sea_orm::Database::connect(&url).await.unwrap();
        let schema = format!("native_grant_{}", Uuid::new_v4().simple());
        admin
            .execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let mut options = sea_orm::ConnectOptions::new(url);
        options.set_schema_search_path(&schema).max_connections(4);
        let db = sea_orm::Database::connect(options).await.unwrap();
        let root = Uuid::new_v4();
        let customer = Uuid::new_v4();
        db.execute_unprepared("CREATE TABLE tenants (id UUID PRIMARY KEY)")
            .await
            .unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            sea_orm::DbBackend::Postgres,
            "INSERT INTO tenants VALUES ($1), ($2)",
            [root.into(), customer.into()],
        ))
        .await
        .unwrap();
        rustok_outbox::SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        verify_native_grant_revocation(db, root, customer).await;
        admin
            .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn static_projection_skips_dormant_settings_before_limit_and_restores_them() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE tenants (id BLOB PRIMARY KEY NOT NULL);
             CREATE VIEW tenant_identity_keys AS SELECT id FROM tenants;
             CREATE TABLE tenant_modules (allowed BOOLEAN NOT NULL DEFAULT TRUE, tenant_id BLOB NOT NULL, module_slug TEXT NOT NULL,
                enabled BOOLEAN, settings TEXT NOT NULL, PRIMARY KEY (tenant_id, module_slug));
             CREATE TABLE module_static_tenant_lifecycle (
                tenant_id BLOB NOT NULL, module_slug TEXT NOT NULL, revision INTEGER NOT NULL,
                active_idempotency_key BLOB, active_claimed_at TEXT,
                PRIMARY KEY (tenant_id, module_slug))",
        )
        .await
        .unwrap();
        let tenant_id = Uuid::new_v4();
        let other_tenant = Uuid::new_v4();
        let sqlite = sea_orm::DbBackend::Sqlite;
        for id in [tenant_id, other_tenant] {
            db.execute_raw(Statement::from_sql_and_values(
                sqlite,
                "INSERT INTO tenants (id) VALUES (?1)",
                [id.into()],
            ))
            .await
            .unwrap();
        }
        let connector = "ai_blog_connector";
        let intent = serde_json::json!({"editorial_policy": "keep"});
        for (tenant, slug, enabled, settings) in [
            (tenant_id, connector, Some(false), intent.clone()),
            (
                tenant_id,
                "archive_unknown",
                None,
                serde_json::json!({"saved": true}),
            ),
            (
                tenant_id,
                "forum",
                Some(true),
                serde_json::json!({"limit": 16}),
            ),
            (
                other_tenant,
                "forum",
                Some(false),
                serde_json::json!({"limit": 99}),
            ),
        ] {
            db.execute_raw(Statement::from_sql_and_values(
                sqlite,
                "INSERT INTO tenant_modules (tenant_id, module_slug, enabled, settings)
                 VALUES (?1, ?2, ?3, ?4)",
                [
                    tenant.into(),
                    slug.into(),
                    enabled.into(),
                    settings.to_string().into(),
                ],
            ))
            .await
            .unwrap();
        }
        db.execute_raw(Statement::from_sql_and_values(
            sqlite,
            "INSERT INTO module_static_tenant_lifecycle (tenant_id, module_slug, revision)
             VALUES (?1, ?2, 7)",
            [tenant_id.into(), connector.into()],
        ))
        .await
        .unwrap();

        // The serving manifest can be smaller than the compiled registry.
        let registry = ModuleRegistry::new()
            .register(SettingsTestModule)
            .register(ConnectorProjectionFixture);
        let writer = ModuleLifecycleDbWriter::new(db.clone(), &registry, vec![connector.into()]);
        let (policy, revisions) = writer
            .static_registry_lifecycle_snapshot(
                tenant_id,
                [connector.to_owned(), "forum".to_owned()],
            )
            .await
            .unwrap();
        assert!(policy.contains("forum"));
        assert!(!policy.contains(connector));
        assert_eq!(revisions[connector].revision, 7);
        assert_eq!(revisions["forum"].revision, 0);
        let absent = ["forum".to_owned()].into();
        let before = writer
            .tenant_override_snapshots(tenant_id, 10)
            .await
            .unwrap();
        assert!(
            writer
                .static_tenant_module_views(tenant_id, 1, &BTreeSet::new())
                .await
                .unwrap()
                .is_empty()
        );
        let visible = writer
            .static_tenant_module_views(tenant_id, 1, &absent)
            .await
            .unwrap();
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].module_slug, "forum");
        assert!(visible[0].enabled);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&visible[0].settings).unwrap(),
            serde_json::json!({"limit": 16})
        );

        // The uncompiled connector and unknown settings row do not make
        // the retained module unavailable or consume the one-row budget.
        let smaller_registry = ModuleRegistry::new().register(SettingsTestModule);
        let missing_code = ModuleLifecycleDbWriter::new(db.clone(), &smaller_registry, vec![]);
        let restored = [connector.to_owned(), "forum".to_owned()].into();
        let remaining = missing_code
            .static_tenant_module_views(tenant_id, 1, &restored)
            .await
            .unwrap();
        assert_eq!(remaining[0].module_slug, "forum");

        let visible = writer
            .static_tenant_module_views(tenant_id, 1, &restored)
            .await
            .unwrap();
        assert_eq!(visible[0].module_slug, connector);
        assert!(!visible[0].enabled);
        assert_eq!(visible[0].revision, 7);
        let exact = writer
            .static_tenant_module_view(tenant_id, connector)
            .await
            .unwrap();
        assert_eq!(exact.revision, visible[0].revision);
        assert_eq!(exact.settings, visible[0].settings);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&visible[0].settings).unwrap(),
            intent
        );
        assert_eq!(
            writer
                .tenant_override_snapshots(tenant_id, 10)
                .await
                .unwrap(),
            before
        );
    }

    #[tokio::test]
    async fn sqlite_policy_and_operator_reads_agree_for_uuid_storage_forms() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE tenants (id BLOB PRIMARY KEY NOT NULL); CREATE VIEW tenant_identity_keys AS SELECT id FROM tenants")
            .await
            .unwrap();
        db.execute_unprepared(
            "CREATE TABLE tenant_modules (allowed BOOLEAN NOT NULL DEFAULT TRUE, tenant_id TEXT NOT NULL, module_slug TEXT NOT NULL, \
             enabled BOOLEAN NULL, settings TEXT NOT NULL, PRIMARY KEY (tenant_id, module_slug))",
        )
        .await
        .unwrap();
        let tenant_id = Uuid::new_v4();
        let foreign_tenant_id = Uuid::new_v4();
        let legacy_tenant_id = Uuid::new_v4();
        for tenant_key in [
            tenant_id.into(),
            foreign_tenant_id.into(),
            legacy_tenant_id.to_string().into(),
        ] {
            db.execute_raw(Statement::from_sql_and_values(
                sea_orm::DbBackend::Sqlite,
                "INSERT INTO tenants (id) VALUES (?1)",
                vec![tenant_key],
            ))
            .await
            .unwrap();
        }
        for (tenant_key, slug, enabled, settings) in [
            (tenant_id.into(), "forum", Some(false), r#"{"value":3}"#),
            (tenant_id.into(), "other", Some(true), "{}"),
            (foreign_tenant_id.into(), "forum", Some(true), "{}"),
            (
                legacy_tenant_id.to_string().into(),
                "forum",
                Some(false),
                "{}",
            ),
        ] {
            db.execute_raw(Statement::from_sql_and_values(
                sea_orm::DbBackend::Sqlite,
                "INSERT INTO tenant_modules (tenant_id, module_slug, enabled, settings) VALUES (?1, ?2, ?3, ?4)",
                vec![tenant_key, slug.into(), enabled.into(), settings.into()],
            ))
            .await
            .unwrap();
        }
        let registry = ModuleRegistry::new().register(SettingsTestModule);
        let writer = ModuleLifecycleDbWriter::new(db.clone(), &registry, vec![]);
        let empty_ambiguous = Uuid::new_v4();
        for key in [empty_ambiguous.into(), empty_ambiguous.to_string().into()] {
            db.execute_raw(Statement::from_sql_and_values(
                sea_orm::DbBackend::Sqlite,
                "INSERT INTO tenants (id) VALUES (?1)",
                vec![key],
            ))
            .await
            .unwrap();
        }
        assert!(writer.overrides(empty_ambiguous).await.is_err());
        assert!(
            writer
                .tenant_override_snapshots(empty_ambiguous, 1)
                .await
                .is_err()
        );
        let mut owner = writer.overrides(tenant_id).await.unwrap();
        let transaction = db.begin().await.unwrap();
        let mut locked =
            crate::policy_revision_consumer::load_tenant_overrides(&transaction, tenant_id)
                .await
                .unwrap();
        transaction.rollback().await.unwrap();
        owner.sort_by(|a, b| a.module_slug.cmp(&b.module_slug));
        locked.sort_by(|a, b| a.module_slug.cmp(&b.module_slug));
        assert_eq!(owner, locked);
        assert_eq!(owner.len(), 2);
        assert_eq!(owner[0].module_slug, "forum");
        assert!(!owner[0].enabled);
        assert_eq!(writer.overrides(legacy_tenant_id).await.unwrap().len(), 1);
        assert_eq!(
            writer.settings(tenant_id, "forum").await.unwrap(),
            serde_json::json!({"value":3})
        );
        assert_eq!(
            writer
                .tenant_override_snapshots(tenant_id, 10)
                .await
                .unwrap()
                .len(),
            2
        );

        db.execute_raw(Statement::from_sql_and_values(
            sea_orm::DbBackend::Sqlite,
            "INSERT INTO tenants (id) VALUES (?1)",
            vec![tenant_id.to_string().into()],
        ))
        .await
        .unwrap();
        assert!(writer.overrides(tenant_id).await.is_err());
        assert!(
            writer
                .tenant_override_snapshots(tenant_id, 1)
                .await
                .is_err()
        );
        assert!(writer.settings(tenant_id, "forum").await.is_err());
        db.execute_raw(Statement::from_sql_and_values(
            sea_orm::DbBackend::Sqlite,
            "DELETE FROM tenants WHERE id = ?1",
            vec![tenant_id.to_string().into()],
        ))
        .await
        .unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            sea_orm::DbBackend::Sqlite,
            "INSERT INTO tenant_modules (tenant_id, module_slug, enabled, settings) VALUES (?1, ?2, NULL, ?3)",
            vec![tenant_id.to_string().into(), "orphan".into(), "{}".into()],
        ))
        .await
        .unwrap();
        let conflict = writer.overrides(tenant_id).await.unwrap_err();
        assert!(matches!(
            &conflict,
            ModuleLifecycleDbWriterError::Configuration(_)
        ));
        assert!(!static_settings_receipt_error(&conflict).retryable);
        assert!(matches!(
            writer.settings(tenant_id, "forum").await,
            Err(ModuleLifecycleDbWriterError::Configuration(_))
        ));
        // The identity check precedes LIMIT, so an orphan on a different
        // module cannot hide just beyond the requested operator page.
        assert!(
            writer
                .tenant_override_snapshots(tenant_id, 1)
                .await
                .is_err()
        );
        let txn = db.begin().await.unwrap();
        assert!(
            crate::policy_revision_consumer::load_tenant_overrides(&txn, tenant_id)
                .await
                .is_err()
        );
        txn.rollback().await.unwrap();
    }

    #[tokio::test]
    async fn policy_read_rejects_more_than_the_bounded_number_of_dormant_rows() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE tenants (id BLOB PRIMARY KEY NOT NULL); CREATE VIEW tenant_identity_keys AS SELECT id FROM tenants")
            .await
            .unwrap();
        db.execute_unprepared(
            "CREATE TABLE tenant_modules (allowed BOOLEAN NOT NULL DEFAULT TRUE, tenant_id TEXT NOT NULL, module_slug TEXT NOT NULL, \
             enabled BOOLEAN NULL, settings TEXT NOT NULL, PRIMARY KEY (tenant_id, module_slug))",
        )
        .await
        .unwrap();
        let tenant_id = Uuid::new_v4();
        db.execute_raw(Statement::from_sql_and_values(
            sea_orm::DbBackend::Sqlite,
            "INSERT INTO tenants (id) VALUES (?1)",
            vec![tenant_id.into()],
        ))
        .await
        .unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            sea_orm::DbBackend::Sqlite,
            "WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n + 1 FROM seq WHERE n < 1001) \
             INSERT INTO tenant_modules (tenant_id, module_slug, enabled, settings) \
             SELECT ?1, printf('module_%04d', n), NULL, '{}' FROM seq",
            vec![tenant_id.into()],
        ))
        .await
        .unwrap();
        let registry = ModuleRegistry::new();
        let writer = ModuleLifecycleDbWriter::new(db.clone(), &registry, vec![]);
        assert!(matches!(
            writer.overrides(tenant_id).await,
            Err(ModuleLifecycleDbWriterError::InvalidTenantOverrideQuery)
        ));
        let transaction = db.begin().await.unwrap();
        assert!(matches!(
            crate::policy_revision_consumer::load_tenant_overrides(&transaction, tenant_id).await,
            Err(ModuleLifecycleDbWriterError::InvalidTenantOverrideQuery)
        ));
        transaction.rollback().await.unwrap();
    }

    #[tokio::test]
    async fn settings_baseline_pins_normalized_receipt_and_depth_limit() {
        let tenant = Uuid::from_u128(1);
        let db = crate::settings_claim::sqlite_settings_receipt_fixture(&[tenant]).await;
        let settings = serde_json::json!({
            "comments_mode": "open",
            "use_reactions": false,
            "storefront_home_page_id": ""
        });
        let request = ModuleLifecycleSettingsReceiptRequest {
            actor_id: Uuid::from_u128(2),
            expected_revision: 0,
            module_slug: "blog",
            settings: &settings,
            expected_enabled: None,
            expected_settings: None,
        };
        let scope = idempotency::OwnerOperationScope::Tenant(tenant);
        idempotency::admit(
            &db,
            scope,
            STATIC_LIFECYCLE_OWNER_SLUG,
            "baseline",
            STATIC_LIFECYCLE_SETTINGS_OPERATION,
            &request,
        )
        .await
        .unwrap();
        let row = db
            .query_one_raw(Statement::from_string(
                sea_orm::DbBackend::Sqlite,
                "SELECT request_hash FROM owner_operation_receipts",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            row.try_get::<String>("", "request_hash").unwrap(),
            "b93237eccb9da9c57d36261d2829552f6b891465d41ad108aea8750fdea897e9"
        );
        let nested =
            |depth| (0..depth).fold(serde_json::json!(0), |value, _| serde_json::json!([value]));
        let valid = nested(63);
        let excessive = nested(64);
        let valid_request = ModuleLifecycleSettingsReceiptRequest {
            settings: &valid,
            ..request
        };
        let invalid_request = ModuleLifecycleSettingsReceiptRequest {
            settings: &excessive,
            ..request
        };
        for (key, request) in [("valid", valid_request), ("excessive", invalid_request)] {
            let result = idempotency::admit(
                &db,
                scope,
                STATIC_LIFECYCLE_OWNER_SLUG,
                key,
                STATIC_LIFECYCLE_SETTINGS_OPERATION,
                &request,
            )
            .await;
            if key == "valid" {
                assert!(matches!(result, Ok(Admission::Run(_))));
            } else {
                assert_eq!(
                    result.err().unwrap().code,
                    "outbox.operation_receipt_request_invalid"
                );
            }
        }
    }

    #[tokio::test]
    async fn sqlite_settings_commands_replay_with_native_and_text_parent_keys() {
        use sea_orm_migration::MigrationTrait;

        let mut options = sea_orm::ConnectOptions::new("sqlite::memory:");
        options
            .max_connections(1)
            .min_connections(1)
            .sqlx_logging(false);
        let db = sea_orm::Database::connect(options).await.unwrap();
        for sql in [
            "PRAGMA foreign_keys = ON",
            "CREATE TABLE tenants (id BLOB PRIMARY KEY NOT NULL); CREATE VIEW tenant_identity_keys AS SELECT id FROM tenants",
            "CREATE TABLE tenant_modules (allowed BOOLEAN NOT NULL DEFAULT TRUE, id BLOB PRIMARY KEY NOT NULL, tenant_id BLOB NOT NULL, module_slug TEXT NOT NULL, \
             enabled BOOLEAN, settings TEXT NOT NULL, settings_schema_digest TEXT, created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, \
             UNIQUE (tenant_id, module_slug), FOREIGN KEY (tenant_id) REFERENCES tenants(id))",
            "CREATE TABLE module_static_tenant_lifecycle (tenant_id BLOB NOT NULL, module_slug TEXT NOT NULL, revision INTEGER NOT NULL, \
             active_idempotency_key BLOB, active_claimed_at TEXT, created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, \
             updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, PRIMARY KEY (tenant_id, module_slug), FOREIGN KEY (tenant_id) REFERENCES tenants(id))",
        ] {
            db.execute_unprepared(sql).await.unwrap();
        }
        db.execute_unprepared("CREATE TABLE module_artifact_activation_locks (scope_kind TEXT NOT NULL, scope_tenant_key TEXT NOT NULL, slug TEXT NOT NULL, PRIMARY KEY (scope_kind, scope_tenant_key, slug))").await.unwrap();
        let manager = sea_orm_migration::SchemaManager::new(&db);
        crate::migrations::m20261117_000093_settings_claim_fences::Migration
            .up(&manager)
            .await
            .unwrap();
        crate::migrations::m20260902_000046_module_transition_and_retention_tables::Migration
            .up(&manager)
            .await
            .unwrap();
        rustok_outbox::SysEventsMigration
            .up(&manager)
            .await
            .unwrap();
        let native = Uuid::new_v4();
        let text = Uuid::new_v4();
        crate::distribution_rollout::install_unmanaged_rollout_fixture(&db).await;
        for parent in [native.into(), text.to_string().into()] {
            db.execute_raw(Statement::from_sql_and_values(
                sea_orm::DbBackend::Sqlite,
                "INSERT INTO tenants (id) VALUES (?1)",
                vec![parent],
            ))
            .await
            .unwrap();
        }
        let registry = ModuleRegistry::new().register(SettingsTestModule);
        let writer = ModuleLifecycleDbWriter::new(db.clone(), &registry, vec![]);
        for tenant_id in [native, text] {
            let raw = r#"{"value":1.0,"nested":[-9223372036854775808,18446744073709551615]}"#;
            let legacy: serde_json::Value = serde_json::from_str(raw).unwrap();
            let command = ModuleLifecycleSettingsCommand {
                tenant_id,
                module_slug: "forum".into(),
                settings: legacy.clone(),
                context: ModuleCommandContext {
                    actor_id: Uuid::new_v4(),
                    tenant_id: Some(tenant_id),
                    trace_id: "test:settings".into(),
                    correlation_id: Uuid::new_v4(),
                    idempotency_key: Uuid::new_v4(),
                },
                expected_revision: 0,
                expected_enabled: None,
                expected_settings: None,
            };
            let saved = writer
                .update_static_normalized_settings(command.clone())
                .await
                .unwrap();
            let mut retry = command.clone();
            retry.settings = rustok_settings::parse_settings_json(raw).unwrap();
            let replay = writer
                .update_static_normalized_settings(retry)
                .await
                .unwrap();
            assert_eq!(saved, replay);
            assert_eq!(saved.revision, 1);
            assert_eq!(saved.settings, legacy);
            assert_eq!(writer.settings(tenant_id, "forum").await.unwrap(), legacy);
            assert!(
                rustok_settings::parse_settings_json(r#"{"value":-9223372036854775809}"#).is_err()
            );
            let mut next = command;
            next.expected_revision = 1;
            next.context.idempotency_key = Uuid::new_v4();
            next.settings = rustok_settings::parse_settings_json(
                r#"{"value":2,"limits":[9007199254740991.0,-9.223372036854775e+18]}"#,
            )
            .unwrap();
            let updated = writer
                .update_static_normalized_settings(next.clone())
                .await
                .unwrap();
            assert_eq!(updated.revision, 2);
            assert_eq!(
                updated.settings["limits"][0].as_f64(),
                Some(9007199254740991.0)
            );
            assert_eq!(
                updated.settings["limits"][1].as_f64(),
                Some(-((i64::MAX - 1023) as f64))
            );
            assert_eq!(
                writer.settings(tenant_id, "forum").await.unwrap(),
                updated.settings
            );
            assert_eq!(
                writer
                    .update_static_normalized_settings(next)
                    .await
                    .unwrap(),
                updated
            );
            let snapshot = writer
                .static_lifecycle_snapshot(tenant_id, "forum")
                .await
                .unwrap();
            assert_eq!(snapshot.revision, 2);
            assert!(snapshot.active_idempotency_key.is_none());
        }
        let outbox_count: i64 = db
            .query_one_raw(Statement::from_string(
                sea_orm::DbBackend::Sqlite,
                "SELECT COUNT(*) AS count FROM sys_events".to_string(),
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "count")
            .unwrap();
        assert_eq!(outbox_count, 4, "one event per committed settings change");
    }

    #[tokio::test]
    async fn unresolved_predecessor_blocks_settings_only_in_matching_scope() {
        use sea_orm_migration::MigrationTrait;

        let tenant = Uuid::new_v4();
        let other_tenant = Uuid::new_v4();
        let db =
            crate::settings_claim::sqlite_settings_receipt_fixture(&[tenant, other_tenant]).await;
        db.execute_unprepared("CREATE TABLE module_artifact_activation_locks (scope_kind TEXT NOT NULL, scope_tenant_key TEXT NOT NULL, slug TEXT NOT NULL, PRIMARY KEY (scope_kind, scope_tenant_key, slug))").await.unwrap();
        let manager = sea_orm_migration::SchemaManager::new(&db);
        crate::migrations::m20260902_000046_module_transition_and_retention_tables::Migration
            .up(&manager)
            .await
            .unwrap();
        db.execute_unprepared(
            "CREATE TABLE module_static_tenant_lifecycle (\
             tenant_id TEXT NOT NULL, module_slug TEXT NOT NULL, revision INTEGER NOT NULL, \
             active_idempotency_key TEXT, active_claimed_at TEXT, \
             created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, \
             updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, \
             PRIMARY KEY (tenant_id, module_slug), FOREIGN KEY (tenant_id) REFERENCES tenants(id))",
        )
        .await
        .unwrap();
        crate::migrations::m20261117_000093_settings_claim_fences::Migration
            .up(&manager)
            .await
            .unwrap();
        let registry = ModuleRegistry::new().register(SettingsTestModule);
        let writer = ModuleLifecycleDbWriter::new(db.clone(), &registry, vec![]);
        let now = chrono::Utc::now();
        let mut checkpoint = crate::ModuleTransitionCheckpoint {
            operation_id: Uuid::new_v4(),
            revision: 1,
            module_slug: "forum".into(),
            tenant_id: Some(other_tenant),
            predecessor_digest: Some("predecessor".into()),
            candidate_digest: "candidate".into(),
            state: crate::ModuleTransitionState::InterventionRequired {
                failure_reason: "operator recovery required".into(),
            },
            security_epoch: crate::GlobalSecurityEpoch::INITIAL,
            fences: crate::ConflictFenceSet::new(vec![]),
            recovery_attempt_count: 0,
            created_at: now,
            updated_at: now,
        };
        crate::TransitionCheckpointStore::save_checkpoint(&db, &checkpoint)
            .await
            .unwrap();
        let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        assert!(
            crate::settings_transition_fence::lock_and_check(&tx, tenant, "forum")
                .await
                .is_ok()
        );
        assert!(matches!(
            crate::settings_transition_fence::lock_and_check(&tx, other_tenant, "forum").await,
            Err(crate::settings_transition_fence::SettingsTransitionFenceError::TransitionInProgress)
        ));
        tx.rollback().await.unwrap();
        assert!(
            writer
                .reject_unverifiable_rollout_settings_write(&db, tenant, "forum")
                .await
                .is_ok()
        );
        assert!(matches!(
            writer
                .reject_unverifiable_rollout_settings_write(&db, other_tenant, "forum")
                .await,
            Err(ModuleLifecycleDbWriterError::InvalidSettingsCommand(_))
        ));
        let command = ModuleLifecycleSettingsCommand {
            tenant_id: other_tenant,
            module_slug: "forum".into(),
            settings: serde_json::json!({"value": 1}),
            context: ModuleCommandContext {
                actor_id: Uuid::new_v4(),
                tenant_id: Some(other_tenant),
                trace_id: "trace".into(),
                correlation_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4(),
            },
            expected_revision: 0,
            expected_enabled: None,
            expected_settings: None,
        };
        assert!(matches!(
            writer
                .update_static_normalized_settings(command.clone())
                .await,
            Err(ModuleLifecycleDbWriterError::InvalidSettingsCommand(_))
        ));
        assert!(
            matches!(writer.update_static_normalized_settings(command).await,
            Err(ModuleLifecycleDbWriterError::OperationReceipt(error))
            if error.code == "modules.static_lifecycle_settings_invalid")
        );
        assert!(
            writer
                .static_lifecycle_snapshot(other_tenant, "forum")
                .await
                .unwrap()
                .active_idempotency_key
                .is_none()
        );

        checkpoint.operation_id = Uuid::new_v4();
        checkpoint.tenant_id = None;
        // First-install transitions also fence settings: the candidate schema
        // is not proven by the absence of a rollback predecessor.
        checkpoint.predecessor_digest = None;
        crate::TransitionCheckpointStore::save_checkpoint(&db, &checkpoint)
            .await
            .unwrap();
        let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        assert!(matches!(
            crate::settings_transition_fence::lock_and_check(&tx, tenant, "forum").await,
            Err(crate::settings_transition_fence::SettingsTransitionFenceError::TransitionInProgress)
        ));
        assert!(
            crate::settings_transition_fence::lock_and_check(&tx, tenant, "other")
                .await
                .is_ok()
        );
        tx.rollback().await.unwrap();
        assert!(matches!(
            writer
                .reject_unverifiable_rollout_settings_write(&db, tenant, "forum")
                .await,
            Err(ModuleLifecycleDbWriterError::InvalidSettingsCommand(_))
        ));
        assert!(
            writer
                .reject_unverifiable_rollout_settings_write(&db, tenant, "other")
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn settings_checkpoint_guard_rechecks_after_the_early_read() {
        use sea_orm_migration::MigrationTrait;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        crate::migrations::m20260902_000046_module_transition_and_retention_tables::Migration
            .up(&sea_orm_migration::SchemaManager::new(&db))
            .await
            .unwrap();
        db.execute_unprepared("CREATE TABLE module_artifact_activation_locks (scope_kind TEXT NOT NULL, scope_tenant_key TEXT NOT NULL, slug TEXT NOT NULL, PRIMARY KEY (scope_kind, scope_tenant_key, slug))").await.unwrap();
        let registry = ModuleRegistry::new().register(SettingsTestModule);
        let writer = ModuleLifecycleDbWriter::new(db.clone(), &registry, vec![]);
        let tenant = Uuid::new_v4();
        assert!(
            writer
                .reject_unverifiable_rollout_settings_write(&db, tenant, "forum")
                .await
                .is_ok()
        );

        let now = chrono::Utc::now();
        let checkpoint = crate::ModuleTransitionCheckpoint {
            operation_id: Uuid::new_v4(),
            revision: 1,
            module_slug: "forum".into(),
            tenant_id: None,
            predecessor_digest: Some("predecessor".into()),
            candidate_digest: "candidate".into(),
            state: crate::ModuleTransitionState::InterventionRequired {
                failure_reason: "operator".into(),
            },
            security_epoch: crate::GlobalSecurityEpoch::INITIAL,
            fences: crate::ConflictFenceSet::new(vec![]),
            recovery_attempt_count: 0,
            created_at: now,
            updated_at: now,
        };
        let creator = db.begin().await.unwrap();
        crate::installation::acquire_artifact_activation_lock(
            &creator,
            &crate::ModuleInstallationScope::Platform,
            "forum",
        )
        .await
        .unwrap();
        crate::TransitionCheckpointStore::save_checkpoint(&creator, &checkpoint)
            .await
            .unwrap();
        creator.commit().await.unwrap();

        let settings = db.begin().await.unwrap();
        crate::installation::acquire_artifact_activation_lock(
            &settings,
            &crate::ModuleInstallationScope::Platform,
            "forum",
        )
        .await
        .unwrap();
        assert!(matches!(
            writer
                .reject_unverifiable_rollout_settings_write(&settings, tenant, "forum")
                .await,
            Err(ModuleLifecycleDbWriterError::InvalidSettingsCommand(_))
        ));
        settings.rollback().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_settings_rechecks_checkpoint_after_lock_wait() {
        use sea_orm_migration::MigrationTrait;

        let url = std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap();
        let db = sea_orm::Database::connect(url).await.unwrap();
        let schema = format!("checkpoint_fence_test_{}", Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let setup = db.begin().await.unwrap();
        setup
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        crate::migrations::m20260902_000046_module_transition_and_retention_tables::Migration
            .up(&sea_orm_migration::SchemaManager::new(&setup))
            .await
            .unwrap();
        setup.execute_unprepared("CREATE TABLE module_artifact_activation_locks (scope_kind TEXT NOT NULL, scope_tenant_key TEXT NOT NULL, slug TEXT NOT NULL, PRIMARY KEY (scope_kind, scope_tenant_key, slug))").await.unwrap();
        crate::distribution_rollout::install_unmanaged_rollout_fixture(&setup).await;
        setup.commit().await.unwrap();

        let creator = db.begin().await.unwrap();
        creator
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        crate::installation::acquire_artifact_activation_lock(
            &creator,
            &crate::ModuleInstallationScope::Platform,
            "forum",
        )
        .await
        .unwrap();
        let now = chrono::Utc::now();
        let checkpoint = crate::ModuleTransitionCheckpoint {
            operation_id: Uuid::new_v4(),
            revision: 1,
            module_slug: "forum".into(),
            tenant_id: None,
            predecessor_digest: Some("predecessor".into()),
            candidate_digest: "candidate".into(),
            state: crate::ModuleTransitionState::InterventionRequired {
                failure_reason: "operator".into(),
            },
            security_epoch: crate::GlobalSecurityEpoch::INITIAL,
            fences: crate::ConflictFenceSet::new(vec![]),
            recovery_attempt_count: 0,
            created_at: now,
            updated_at: now,
        };
        crate::TransitionCheckpointStore::save_checkpoint(&creator, &checkpoint)
            .await
            .unwrap();

        let worker_db = db.clone();
        let worker_schema = schema.clone();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let mut worker = tokio::spawn(async move {
            let registry = ModuleRegistry::new().register(SettingsTestModule);
            let writer = ModuleLifecycleDbWriter::new(worker_db.clone(), &registry, vec![]);
            let settings = worker_db
                .begin_with_config(Some(sea_orm::IsolationLevel::ReadCommitted), None)
                .await
                .unwrap();
            settings
                .execute_unprepared(&format!("SET LOCAL search_path TO {worker_schema}"))
                .await
                .unwrap();
            let tenant = Uuid::new_v4();
            assert!(
                writer
                    .reject_unverifiable_rollout_settings_write(&settings, tenant, "forum")
                    .await
                    .is_ok()
            );
            ready_tx.send(()).unwrap();
            crate::installation::acquire_artifact_activation_lock(
                &settings,
                &crate::ModuleInstallationScope::Platform,
                "forum",
            )
            .await
            .unwrap();
            let blocked = matches!(
                writer
                    .reject_unverifiable_rollout_settings_write(&settings, tenant, "forum")
                    .await,
                Err(ModuleLifecycleDbWriterError::InvalidSettingsCommand(_))
            );
            settings.rollback().await.unwrap();
            blocked
        });
        ready_rx.await.unwrap();
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(150), &mut worker)
                .await
                .is_err(),
            "settings lock must wait for creator"
        );
        creator.commit().await.unwrap();
        assert!(
            worker.await.unwrap(),
            "the post-lock read must see the committed checkpoint"
        );
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn uncertain_claim_keeps_request_fingerprint() {
        let tenant_id = Uuid::new_v4();
        let db = crate::settings_claim::sqlite_settings_receipt_fixture(&[tenant_id]).await;
        // Deliberately omit the lifecycle aggregate table: the claim fails
        // after receipt admission, while its outcome is treated as uncertain.
        let registry = ModuleRegistry::new().register(SettingsTestModule);
        let writer = ModuleLifecycleDbWriter::new(db, &registry, vec![]);
        let mut command = ModuleLifecycleSettingsCommand {
            tenant_id,
            module_slug: "forum".into(),
            settings: serde_json::json!({"value": 1}),
            context: ModuleCommandContext {
                actor_id: Uuid::new_v4(),
                tenant_id: Some(tenant_id),
                trace_id: "trace".into(),
                correlation_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4(),
            },
            expected_revision: 0,
            expected_enabled: None,
            expected_settings: None,
        };
        assert!(matches!(
            writer
                .update_static_normalized_settings(command.clone())
                .await,
            Err(ModuleLifecycleDbWriterError::Database(message))
                if message.contains("no such table: module_static_tenant_lifecycle")
        ));
        assert!(matches!(
            writer.update_static_normalized_settings(command.clone()).await,
            Err(ModuleLifecycleDbWriterError::OperationReceipt(error))
                if error.code == "outbox.operation_receipt_in_progress"
        ));
        command.settings = serde_json::json!({"value": 2});
        assert!(
            matches!(writer.update_static_normalized_settings(command).await,
            Err(ModuleLifecycleDbWriterError::OperationReceipt(error)) if error.code == "outbox.operation_receipt_conflict")
        );
    }

    #[tokio::test]
    async fn retryable_settings_failure_keeps_receipt_processing_and_preserves_fingerprint() {
        let tenant = Uuid::new_v4();
        let db = crate::settings_claim::sqlite_settings_receipt_fixture(&[tenant]).await;
        let registry = ModuleRegistry::new();
        let writer = ModuleLifecycleDbWriter::new(db.clone(), &registry, vec![]);
        let scope = idempotency::OwnerOperationScope::Tenant(tenant);
        let request = serde_json::json!({"module": "forum"});
        let lease = match idempotency::admit(
            &db,
            scope,
            STATIC_LIFECYCLE_OWNER_SLUG,
            "same-key",
            STATIC_LIFECYCLE_SETTINGS_OPERATION,
            &request,
        )
        .await
        .unwrap()
        {
            Admission::Run(lease) => lease,
            _ => panic!("first admission must run"),
        };
        writer
            .fail_static_settings_operation(
                lease,
                &ModuleLifecycleDbWriterError::Database("unavailable".into()),
            )
            .await
            .unwrap();
        assert!(matches!(
            idempotency::admit(
                &db, scope, STATIC_LIFECYCLE_OWNER_SLUG, "same-key",
                STATIC_LIFECYCLE_SETTINGS_OPERATION, &request,
            ).await,
            Err(error) if error.code == "outbox.operation_receipt_in_progress"
        ));
        let different_request = serde_json::json!({"module": "other"});
        assert!(matches!(
            idempotency::admit(
                &db, scope, STATIC_LIFECYCLE_OWNER_SLUG, "same-key",
                STATIC_LIFECYCLE_SETTINGS_OPERATION, &different_request,
            ).await,
            Err(error) if error.code == "outbox.operation_receipt_conflict"
        ));
    }

    #[tokio::test]
    async fn settings_cleanup_failure_keeps_receipt_and_both_errors() {
        let tenant = Uuid::new_v4();
        let db = crate::settings_claim::sqlite_settings_receipt_fixture(&[tenant]).await;
        let registry = ModuleRegistry::new();
        let writer = ModuleLifecycleDbWriter::new(db.clone(), &registry, vec![]);
        let scope = idempotency::OwnerOperationScope::Tenant(tenant);
        let request = serde_json::json!({"module": "forum"});
        let lease = match idempotency::admit(
            &db,
            scope,
            STATIC_LIFECYCLE_OWNER_SLUG,
            "cleanup-key",
            STATIC_LIFECYCLE_SETTINGS_OPERATION,
            &request,
        )
        .await
        .unwrap()
        {
            Admission::Run(lease) => lease,
            _ => panic!("first admission must run"),
        };
        // No lifecycle table: releasing the aggregate fails. The original
        // error and processing receipt must survive the cleanup failure.
        let error = ModuleLifecycleDbWriterError::SettingsSnapshotConflict;
        assert!(matches!(
            writer.abandon_static_settings_operation(
                lease, tenant, "forum", &error,
            ).await,
            Err(ModuleLifecycleDbWriterError::Database(message))
                if message.contains(&error.to_string())
                    && message.contains("releasing the lifecycle claim failed")
        ));
        assert!(matches!(
            idempotency::admit(
                &db, scope, STATIC_LIFECYCLE_OWNER_SLUG, "cleanup-key",
                STATIC_LIFECYCLE_SETTINGS_OPERATION, &request,
            ).await,
            Err(error) if error.code == "outbox.operation_receipt_in_progress"
        ));
    }

    #[test]
    fn settings_receipts_treat_infrastructure_failures_as_retryable_and_conflicts_as_terminal() {
        let database = ModuleLifecycleDbWriterError::Database("connection lost".into());
        let storage = ModuleLifecycleDbWriterError::Settings(ModuleOperationStoreError::Database(
            "unavailable".into(),
        ));
        let busy = ModuleLifecycleDbWriterError::Lifecycle(
            ModuleLifecycleExecutionError::OperationInProgress {
                module_slug: "forum".into(),
            },
        );
        assert!(static_settings_receipt_error(&database).retryable);
        assert!(static_settings_receipt_error(&storage).retryable);
        let busy_receipt = static_settings_receipt_error(&busy);
        assert!(!busy_receipt.retryable);
        assert_eq!(
            busy_receipt.code,
            "modules.static_lifecycle_operation_in_progress"
        );
    }

    #[test]
    fn static_lifecycle_projection_keeps_owner_settings_and_revision_together() {
        let tenant_id = Uuid::new_v4();
        let mut revisions = BTreeMap::new();
        revisions.insert(
            "forum".to_string(),
            StaticTenantLifecycleSnapshot {
                tenant_id,
                module_slug: "forum".to_string(),
                revision: 4,
                active_idempotency_key: None,
            },
        );

        let views = project_static_tenant_module_views(
            vec![TenantModuleOverrideSnapshot {
                module_slug: "forum".to_string(),
                enabled: Some(true),
                settings: serde_json::json!({ "visibility": "public" }),
            }],
            &revisions,
            // Explicit intent never consults the platform default.
            &|_| None,
        )
        .expect("owner projection");

        assert_eq!(views.len(), 1);
        assert_eq!(views[0].module_slug, "forum");
        assert!(views[0].enabled);
        assert_eq!(views[0].settings, r#"{"visibility":"public"}"#);
        assert_eq!(views[0].revision, 4);
    }

    #[test]
    fn static_lifecycle_projection_fails_closed_without_a_matching_revision() {
        let error = project_static_tenant_module_views(
            vec![TenantModuleOverrideSnapshot {
                module_slug: "forum".to_string(),
                enabled: Some(true),
                settings: serde_json::json!({}),
            }],
            &BTreeMap::new(),
            &|_| None,
        )
        .expect_err("missing aggregate revision must not become a synthetic response");

        assert!(
            error
                .to_string()
                .contains("missing static lifecycle revision")
        );
    }
}
