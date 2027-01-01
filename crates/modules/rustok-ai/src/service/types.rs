use chrono::{DateTime, Utc};
use once_cell::sync::Lazy;
use rustok_api::Permission;
use rustok_core::events::TransactionalEventBus;
use rustok_core::registry::ModuleRegistry;
use rustok_secrets::{SecretRef, SecretResolverRegistry};
use sea_orm::DatabaseConnection;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::sync::watch;
use uuid::Uuid;

use crate::blog_draft::{AiBlogDraftPort, SharedAiBlogDraftFactory};
use crate::generated_image_sink::{GeneratedImageSink, SharedGeneratedImageSinkFactory};
use crate::model::{
    AiRunDecisionTrace, ChatMessageRole, ExecutionMode, ExecutionOverride, ProviderCapability,
    ProviderUsagePolicy, ToolCall, ToolTrace,
};
use crate::order_status_reader::{AiOrderStatusReader, SharedAiOrderStatusReaderFactory};
use crate::product_catalog::{AiProductCopyWriter, AiProductReader, SharedAiProductCatalogFactory};
use crate::{AiError, AiResult, AiTaskDataClassification, ProviderSlug, ProviderTargetId};

type AiRunCancellationSenders = HashMap<Uuid, watch::Sender<()>>;
type SharedAiRunCancellations = Arc<Mutex<AiRunCancellationSenders>>;

static AI_RUN_CANCELLATIONS: Lazy<SharedAiRunCancellations> =
    Lazy::new(|| Arc::new(Mutex::new(HashMap::new())));

#[derive(Clone)]
pub struct SharedAiSecretResolverRegistry(pub SecretResolverRegistry);

#[derive(Clone)]
pub struct SharedAiEgressPolicy(pub crate::ProviderEgressPolicy);

#[derive(Clone)]
pub struct SharedAiProviderTargetCatalog(pub crate::AiProviderTargetCatalog);

#[derive(Clone)]
pub struct SharedAiStructuredResultKeyringConfig(pub crate::AiStructuredResultKeyringConfig);

/// Deployment-composed owner port for read-only order status enrichment.
/// The AI runtime never constructs the owner service or mutates orders.
/// Host-composed Product read port for advisory enrichment and copy generation.
#[derive(Clone)]
pub struct SharedAiRagRetrievalPort(pub Arc<dyn crate::RagRetrievalPort>);

#[derive(Clone)]
pub struct AiHostRuntime {
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
    module_registry: ModuleRegistry,
    language_policy: Option<Arc<dyn rustok_api::LocalePolicyPort>>,
    blog_draft_port: Option<Arc<dyn AiBlogDraftPort>>,
    generated_image_sink: Option<Arc<dyn GeneratedImageSink>>,
    alloy_script_assist: Option<alloy_ports::SharedAlloyScriptAssistPort>,
    secret_registry: SecretResolverRegistry,
    egress_policy: crate::ProviderEgressPolicy,
    provider_targets: crate::AiProviderTargetCatalog,
    order_status_port: Option<Arc<dyn AiOrderStatusReader>>,
    product_catalog_read_port: Option<Arc<dyn AiProductReader>>,
    product_catalog_command_port: Option<Arc<dyn AiProductCopyWriter>>,
    rag_retrieval_port: Option<Arc<dyn crate::RagRetrievalPort>>,
    #[cfg(test)]
    test_inference_engine: Option<Arc<dyn crate::engine::InferenceEngine>>,
    cancellations: Arc<Mutex<HashMap<Uuid, watch::Sender<()>>>>,
}

/// Builds the canonical AI runtime from the host's neutral shared-service
/// context. Transport adapters must use this factory instead of constructing
/// their own capability runtime.
pub fn ai_host_runtime_from_context(
    context: &rustok_api::HostRuntimeContext,
) -> AiResult<AiHostRuntime> {
    let event_bus = context
        .shared_get::<TransactionalEventBus>()
        .ok_or_else(|| {
            AiError::InvalidConfig(
                "AI requires TransactionalEventBus in HostRuntimeContext".to_string(),
            )
        })?;
    let module_registry = context.shared_get::<ModuleRegistry>().ok_or_else(|| {
        AiError::InvalidConfig("AI requires ModuleRegistry in HostRuntimeContext".to_string())
    })?;
    let secret_registry = context
        .shared_get::<SharedAiSecretResolverRegistry>()
        .ok_or_else(|| {
            AiError::InvalidConfig(
                "AI requires SharedAiSecretResolverRegistry in HostRuntimeContext".to_string(),
            )
        })?
        .0;
    let egress_policy = context
        .shared_get::<SharedAiEgressPolicy>()
        .ok_or_else(|| {
            AiError::InvalidConfig(
                "AI requires SharedAiEgressPolicy in HostRuntimeContext".to_string(),
            )
        })?
        .0;
    let provider_targets = context
        .shared_get::<SharedAiProviderTargetCatalog>()
        .ok_or_else(|| {
            AiError::InvalidConfig(
                "AI requires SharedAiProviderTargetCatalog in HostRuntimeContext".to_string(),
            )
        })?
        .0;
    let order_status_port = context
        .shared_get::<SharedAiOrderStatusReaderFactory>()
        .and_then(|factory| (factory.0)(context));
    let (product_catalog_read_port, product_catalog_command_port) = context
        .shared_get::<SharedAiProductCatalogFactory>()
        .and_then(|factory| (factory.0)(context))
        .map_or((None, None), |access| (Some(access.reader), access.writer));
    let rag_retrieval_port = context
        .shared_get::<SharedAiRagRetrievalPort>()
        .map(|shared| shared.0);

    let runtime = AiHostRuntime::new(
        context.db_clone(),
        event_bus,
        module_registry,
        secret_registry,
        egress_policy,
        provider_targets,
    )
    .with_language_policy(context.shared_get::<Arc<dyn rustok_api::LocalePolicyPort>>())
    .with_blog_draft_port(
        context
            .shared_get::<SharedAiBlogDraftFactory>()
            .and_then(|factory| (factory.0)(context)),
    )
    .with_generated_image_sink(
        context
            .shared_get::<SharedGeneratedImageSinkFactory>()
            .and_then(|factory| (factory.0)(context)),
    )
    .with_alloy_script_assist(context.shared_get::<alloy_ports::SharedAlloyScriptAssistPort>())
    .with_order_status_port(order_status_port)
    .with_product_catalog_read_port(product_catalog_read_port)
    .with_product_catalog_command_port(product_catalog_command_port)
    .with_rag_retrieval_port(rag_retrieval_port);
    Ok(runtime)
}

impl AiHostRuntime {
    pub(crate) fn new(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        module_registry: ModuleRegistry,
        secret_registry: SecretResolverRegistry,
        egress_policy: crate::ProviderEgressPolicy,
        provider_targets: crate::AiProviderTargetCatalog,
    ) -> Self {
        Self {
            db,
            event_bus,
            module_registry,
            language_policy: None,
            blog_draft_port: None,
            generated_image_sink: None,
            alloy_script_assist: None,
            secret_registry,
            egress_policy,
            provider_targets,
            order_status_port: None,
            product_catalog_read_port: None,
            product_catalog_command_port: None,
            rag_retrieval_port: None,
            #[cfg(test)]
            test_inference_engine: None,
            cancellations: Arc::clone(&AI_RUN_CANCELLATIONS),
        }
    }

    pub(crate) fn with_language_policy(
        mut self,
        policy: Option<Arc<dyn rustok_api::LocalePolicyPort>>,
    ) -> Self {
        self.language_policy = policy;
        self
    }

    pub(crate) fn language_policy(&self) -> AiResult<&dyn rustok_api::LocalePolicyPort> {
        self.language_policy
            .as_deref()
            .ok_or_else(|| AiError::InvalidConfig("Language policy is not configured".into()))
    }

    pub(crate) fn with_blog_draft_port(mut self, port: Option<Arc<dyn AiBlogDraftPort>>) -> Self {
        self.blog_draft_port = port;
        self
    }

    pub(crate) fn blog_draft_port(&self) -> Option<Arc<dyn AiBlogDraftPort>> {
        self.blog_draft_port.clone()
    }

    pub(crate) fn with_generated_image_sink(
        mut self,
        sink: Option<Arc<dyn GeneratedImageSink>>,
    ) -> Self {
        self.generated_image_sink = sink;
        self
    }

    pub(crate) fn with_alloy_script_assist(
        mut self,
        alloy_script_assist: Option<alloy_ports::SharedAlloyScriptAssistPort>,
    ) -> Self {
        self.alloy_script_assist = alloy_script_assist;
        self
    }

    pub(crate) fn with_order_status_port(
        mut self,
        order_status_port: Option<Arc<dyn AiOrderStatusReader>>,
    ) -> Self {
        self.order_status_port = order_status_port;
        self
    }

    pub(crate) fn with_product_catalog_read_port(
        mut self,
        product_catalog_read_port: Option<Arc<dyn AiProductReader>>,
    ) -> Self {
        self.product_catalog_read_port = product_catalog_read_port;
        self
    }

    pub(crate) fn with_product_catalog_command_port(
        mut self,
        product_catalog_command_port: Option<Arc<dyn AiProductCopyWriter>>,
    ) -> Self {
        self.product_catalog_command_port = product_catalog_command_port;
        self
    }

    pub(crate) fn with_rag_retrieval_port(
        mut self,
        rag_retrieval_port: Option<Arc<dyn crate::RagRetrievalPort>>,
    ) -> Self {
        self.rag_retrieval_port = rag_retrieval_port;
        self
    }

    /// Test-only deterministic provider seam. Production runtime construction
    /// always resolves inference through the deployment-owned provider target.
    #[cfg(test)]
    pub(crate) fn with_test_inference_engine(
        mut self,
        engine: Arc<dyn crate::engine::InferenceEngine>,
    ) -> Self {
        self.test_inference_engine = Some(engine);
        self
    }

    #[cfg(test)]
    pub(crate) fn test_inference_engine(&self) -> Option<Arc<dyn crate::engine::InferenceEngine>> {
        self.test_inference_engine.clone()
    }

    pub fn secret_registry(&self) -> &SecretResolverRegistry {
        &self.secret_registry
    }

    pub fn egress_policy(&self) -> &crate::ProviderEgressPolicy {
        &self.egress_policy
    }

    pub fn provider_targets(&self) -> &crate::AiProviderTargetCatalog {
        &self.provider_targets
    }

    pub(crate) fn order_status_port(&self) -> Option<Arc<dyn AiOrderStatusReader>> {
        self.order_status_port.clone()
    }

    pub(crate) fn product_catalog_read_port(&self) -> Option<Arc<dyn AiProductReader>> {
        self.product_catalog_read_port.clone()
    }

    pub(crate) fn product_catalog_command_port(&self) -> Option<Arc<dyn AiProductCopyWriter>> {
        self.product_catalog_command_port.clone()
    }

    pub fn rag_retrieval_port(&self) -> Option<Arc<dyn crate::RagRetrievalPort>> {
        self.rag_retrieval_port.clone()
    }

    pub fn register_run_cancellation(&self, run_id: Uuid) -> watch::Receiver<()> {
        let (sender, receiver) = watch::channel(());
        self.cancellations
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(run_id, sender);
        receiver
    }

    pub fn cancel_active_run(&self, run_id: Uuid) {
        if let Some(sender) = self
            .cancellations
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&run_id)
            && sender.send(()).is_err()
        {
            tracing::debug!(%run_id, "cancellation receiver was already dropped");
        }
    }

    pub fn complete_run_cancellation(&self, run_id: Uuid) {
        self.cancellations
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&run_id);
    }

    pub fn db(&self) -> &DatabaseConnection {
        &self.db
    }

    pub fn db_clone(&self) -> DatabaseConnection {
        self.db.clone()
    }

    pub fn event_bus(&self) -> TransactionalEventBus {
        self.event_bus.clone()
    }

    pub fn module_registry(&self) -> ModuleRegistry {
        self.module_registry.clone()
    }

    pub(crate) fn generated_image_sink(&self) -> Option<&dyn GeneratedImageSink> {
        self.generated_image_sink.as_deref()
    }

    pub(crate) fn alloy_script_assist(&self) -> Option<&dyn alloy_ports::AlloyScriptAssistPort> {
        self.alloy_script_assist
            .as_ref()
            .map(|port| port.0.as_ref())
    }
}

#[derive(Debug, Clone)]
pub struct AiOperatorContext {
    pub tenant_id: Uuid,
    pub user_id: Uuid,
    pub permissions: Vec<Permission>,
    pub role_slugs: Vec<String>,
    pub preferred_locale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateAiProviderProfileInput {
    pub slug: String,
    pub display_name: String,
    pub provider_target_id: ProviderTargetId,
    pub model: String,
    pub credential_refs: BTreeMap<String, SecretRef>,
    pub temperature: Option<f32>,
    pub max_tokens: Option<i32>,
    pub capabilities: Vec<ProviderCapability>,
    pub usage_policy: ProviderUsagePolicy,
    pub metadata: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateAiProviderProfileInput {
    pub display_name: String,
    pub provider_target_id: ProviderTargetId,
    pub model: String,
    pub credential_refs: BTreeMap<String, SecretRef>,
    pub temperature: Option<f32>,
    pub max_tokens: Option<i32>,
    pub capabilities: Vec<ProviderCapability>,
    pub usage_policy: ProviderUsagePolicy,
    pub metadata: serde_json::Value,
    pub is_active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PutAiStructuredBudgetPolicyInput {
    pub currency_code: String,
    pub limit_minor_units: u64,
    pub max_concurrent: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PutAiStructuredProviderPolicyInput {
    pub provider_profile_id: Uuid,
    pub allowed_classifications: Vec<AiTaskDataClassification>,
    pub currency_code: String,
    pub input_cost_per_million_minor: u64,
    pub output_cost_per_million_minor: u64,
    pub max_concurrent: u32,
    pub is_active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiStructuredBudgetPolicyRecord {
    pub id: Uuid,
    pub currency_code: String,
    pub limit_minor_units: u64,
    pub reserved_minor_units: u64,
    pub committed_minor_units: u64,
    pub max_concurrent: u32,
    pub in_flight: u32,
    pub revision: u64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiStructuredProviderPolicyRecord {
    pub id: Uuid,
    pub provider_profile_id: Uuid,
    pub allowed_classifications: Vec<AiTaskDataClassification>,
    pub currency_code: String,
    pub input_cost_per_million_minor: u64,
    pub output_cost_per_million_minor: u64,
    pub max_concurrent: u32,
    pub in_flight: u32,
    pub is_active: bool,
    pub revision: u64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateAiTaskProfileInput {
    pub slug: String,
    pub display_name: String,
    pub description: Option<String>,
    pub target_capability: ProviderCapability,
    pub system_prompt: Option<String>,
    pub allowed_provider_profile_ids: Vec<Uuid>,
    pub preferred_provider_profile_ids: Vec<Uuid>,
    pub fallback_strategy: String,
    pub tool_profile_id: Option<Uuid>,
    pub approval_policy: serde_json::Value,
    pub default_execution_mode: ExecutionMode,
    pub metadata: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateAiTaskProfileInput {
    pub display_name: String,
    pub description: Option<String>,
    pub target_capability: ProviderCapability,
    pub system_prompt: Option<String>,
    pub allowed_provider_profile_ids: Vec<Uuid>,
    pub preferred_provider_profile_ids: Vec<Uuid>,
    pub fallback_strategy: String,
    pub tool_profile_id: Option<Uuid>,
    pub approval_policy: serde_json::Value,
    pub default_execution_mode: ExecutionMode,
    pub metadata: serde_json::Value,
    pub is_active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateAiToolProfileInput {
    pub slug: String,
    pub display_name: String,
    pub description: Option<String>,
    pub allowed_tools: Vec<String>,
    pub denied_tools: Vec<String>,
    pub sensitive_tools: Vec<String>,
    pub metadata: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateAiToolProfileInput {
    pub display_name: String,
    pub description: Option<String>,
    pub allowed_tools: Vec<String>,
    pub denied_tools: Vec<String>,
    pub sensitive_tools: Vec<String>,
    pub metadata: serde_json::Value,
    pub is_active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartAiChatSessionInput {
    pub title: String,
    pub provider_profile_id: Option<Uuid>,
    pub task_profile_id: Option<Uuid>,
    pub tool_profile_id: Option<Uuid>,
    pub execution_mode: Option<ExecutionMode>,
    pub override_config: ExecutionOverride,
    pub locale: Option<String>,
    pub initial_message: Option<String>,
    pub metadata: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunAiTaskJobInput {
    pub title: String,
    pub provider_profile_id: Option<Uuid>,
    pub model_override: Option<String>,
    pub task_profile_id: Uuid,
    pub execution_mode: Option<ExecutionMode>,
    pub locale: Option<String>,
    pub task_input_json: serde_json::Value,
    pub metadata: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendAiChatMessageInput {
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResumeAiApprovalInput {
    pub approved: bool,
    pub reason: Option<String>,
}

/// Resolves an owner-declared workflow stage gate before it may be claimed by
/// the scheduler. This is distinct from an approval request emitted by an
/// already running model tool call.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolveAiAgentWorkflowStageApprovalInput {
    pub approved: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateAiAgentPrincipalInput {
    pub slug: String,
    pub descriptor_owner: String,
    pub descriptor_slug: String,
    /// Values must be selected from the platform-owned tenant RBAC catalog.
    /// Permissions are derived from these roles and never accepted directly.
    pub role_slugs: Vec<String>,
    pub metadata: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateAiAgentPrincipalInput {
    /// Replaces the complete catalogued role assignment.
    pub role_slugs: Vec<String>,
    pub metadata: serde_json::Value,
    pub is_active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateAiAgentModelAssignmentInput {
    pub agent_principal_id: Uuid,
    pub provider_profile_id: Uuid,
    pub model_override: Option<String>,
    pub execution_mode: ExecutionMode,
    pub metadata: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateAiAgentModelAssignmentInput {
    pub model_override: Option<String>,
    pub execution_mode: ExecutionMode,
    pub metadata: serde_json::Value,
    pub is_active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateAiAgentWorkflowRunInput {
    pub workflow_owner: String,
    pub workflow_slug: String,
    /// Maps each owner-declared stage id to its tenant-scoped agent principal.
    pub stage_principal_ids: BTreeMap<String, Uuid>,
    /// Maps each owner-declared stage id to an active assignment for that principal.
    pub stage_model_assignment_ids: BTreeMap<String, Uuid>,
    /// Owner-validated task input for each stage execution binding.
    pub stage_input_payloads: BTreeMap<String, serde_json::Value>,
    pub input_payload: serde_json::Value,
    pub metadata: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiProviderProfileRecord {
    pub id: Uuid,
    pub slug: String,
    pub display_name: String,
    pub provider_slug: ProviderSlug,
    pub provider_target_id: ProviderTargetId,
    pub model: String,
    pub credential_refs: BTreeMap<String, SecretRef>,
    pub temperature: Option<f32>,
    pub max_tokens: Option<i32>,
    pub is_active: bool,
    pub has_credentials: bool,
    pub capabilities: Vec<ProviderCapability>,
    pub usage_policy: ProviderUsagePolicy,
    pub metadata: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiAgentPrincipalRecord {
    pub id: Uuid,
    pub slug: String,
    pub descriptor_owner: String,
    pub descriptor_slug: String,
    pub role_slugs: Vec<String>,
    pub permission_slugs: Vec<String>,
    pub is_active: bool,
    pub metadata: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiAgentModelAssignmentRecord {
    pub id: Uuid,
    pub agent_principal_id: Uuid,
    pub provider_profile_id: Uuid,
    pub model_override: Option<String>,
    pub execution_mode: ExecutionMode,
    pub is_active: bool,
    pub metadata: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiTaskProfileRecord {
    pub id: Uuid,
    pub slug: String,
    pub display_name: String,
    pub description: Option<String>,
    pub target_capability: ProviderCapability,
    pub system_prompt: Option<String>,
    pub allowed_provider_profile_ids: Vec<Uuid>,
    pub preferred_provider_profile_ids: Vec<Uuid>,
    pub fallback_strategy: String,
    pub tool_profile_id: Option<Uuid>,
    pub approval_policy: serde_json::Value,
    pub default_execution_mode: ExecutionMode,
    pub is_active: bool,
    pub metadata: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiToolProfileRecord {
    pub id: Uuid,
    pub slug: String,
    pub display_name: String,
    pub description: Option<String>,
    pub allowed_tools: Vec<String>,
    pub denied_tools: Vec<String>,
    pub sensitive_tools: Vec<String>,
    pub is_active: bool,
    pub metadata: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiChatMessageRecord {
    pub id: Uuid,
    pub session_id: Uuid,
    pub run_id: Option<Uuid>,
    pub role: ChatMessageRole,
    pub content: Option<String>,
    pub name: Option<String>,
    pub tool_call_id: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub metadata: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub created_by: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiChatRunRecord {
    pub id: Uuid,
    pub session_id: Uuid,
    pub provider_profile_id: Uuid,
    pub task_profile_id: Option<Uuid>,
    pub tool_profile_id: Option<Uuid>,
    pub status: String,
    pub model: String,
    pub execution_mode: ExecutionMode,
    pub execution_path: ExecutionMode,
    pub requested_locale: Option<String>,
    pub resolved_locale: String,
    pub temperature: Option<f32>,
    pub max_tokens: Option<i32>,
    pub error_message: Option<String>,
    pub pending_approval_id: Option<Uuid>,
    pub decision_trace: AiRunDecisionTrace,
    pub metadata: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub started_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiRecentRunRecord {
    pub id: Uuid,
    pub session_id: Uuid,
    pub session_title: String,
    pub provider_profile_id: Uuid,
    pub provider_display_name: String,
    pub provider_slug: ProviderSlug,
    pub task_profile_id: Option<Uuid>,
    pub task_profile_slug: Option<String>,
    pub status: String,
    pub model: String,
    pub execution_mode: ExecutionMode,
    pub execution_path: ExecutionMode,
    pub execution_target: Option<String>,
    pub requested_locale: Option<String>,
    pub resolved_locale: String,
    pub error_message: Option<String>,
    pub started_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
    pub duration_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiApprovalRequestRecord {
    pub id: Uuid,
    pub session_id: Uuid,
    pub run_id: Uuid,
    pub approval_batch_id: String,
    pub tool_name: String,
    pub tool_call_id: String,
    pub tool_input: serde_json::Value,
    pub reason: Option<String>,
    pub status: String,
    pub resolved_by: Option<Uuid>,
    pub resolved_at: Option<DateTime<Utc>>,
    pub metadata: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiChatSessionSummary {
    pub id: Uuid,
    pub title: String,
    pub provider_profile_id: Uuid,
    pub task_profile_id: Option<Uuid>,
    pub tool_profile_id: Option<Uuid>,
    pub execution_mode: ExecutionMode,
    pub requested_locale: Option<String>,
    pub resolved_locale: String,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub latest_run_status: Option<String>,
    pub pending_approvals: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiChatSessionDetail {
    pub session: AiChatSessionSummary,
    pub provider_profile: AiProviderProfileRecord,
    pub task_profile: Option<AiTaskProfileRecord>,
    pub tool_profile: Option<AiToolProfileRecord>,
    pub messages: Vec<AiChatMessageRecord>,
    pub runs: Vec<AiChatRunRecord>,
    pub tool_traces: Vec<ToolTrace>,
    pub approvals: Vec<AiApprovalRequestRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiSendMessageResult {
    pub session: AiChatSessionDetail,
    pub run: AiChatRunRecord,
}
