use rustok_api::context::{ChannelResolutionSource, ChannelResolutionTraceStep};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub struct ChannelAdminBootstrapRequest {
    pub channel_page: u32,
    pub policy_page: u32,
    pub channel_id: Option<uuid::Uuid>,
    pub policy_set_id: Option<uuid::Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub struct ChannelAdminPage {
    pub page: u32,
    pub per_page: u32,
    pub total: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct ChannelAdminOption {
    pub id: String,
    pub slug: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct ChannelAdminLegacyNames {
    pub channels: std::collections::BTreeMap<String, String>,
    pub policy_sets: std::collections::BTreeMap<String, String>,
}

/// Exact editable values only, never the projected display name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelAdminExactNames {
    pub locale: String,
    pub channels: std::collections::BTreeMap<String, String>,
    pub policy_sets: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub channel_revisions: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub policy_set_revisions: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct ChannelAdminBootstrap {
    pub current_channel: Option<ResolvedChannelContext>,
    pub channels: Vec<ChannelDetail>,
    pub channel_page: ChannelAdminPage,
    pub policy_sets: Vec<ChannelResolutionPolicySetDetail>,
    pub policy_page: ChannelAdminPage,
    pub channel_options: Vec<ChannelAdminOption>,
    pub legacy_names: ChannelAdminLegacyNames,
    #[serde(default)]
    pub exact_names: ChannelAdminExactNames,
    pub available_modules: Vec<AvailableModuleItem>,
    pub oauth_apps: Vec<AvailableOauthAppItem>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct ResolvedChannelContext {
    pub id: String,
    pub tenant_id: String,
    pub slug: String,
    pub name: String,
    pub is_active: bool,
    pub target_type: Option<String>,
    pub target_value: Option<String>,
    pub settings: Value,
    pub resolution_source: ChannelResolutionSource,
    pub resolution_trace: Vec<ChannelResolutionTraceStep>,
}

/// Source of a rendered name; this is presentation metadata, not an editable value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChannelNameDisplaySource {
    Translation { locale: String },
    Slug,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct ChannelDetail {
    pub channel: ChannelRecord,
    pub targets: Vec<ChannelTargetRecord>,
    pub module_bindings: Vec<ChannelModuleBindingRecord>,
    pub oauth_apps: Vec<ChannelOauthAppRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name_source: Option<ChannelNameDisplaySource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translation_resource:
        Option<rustok_ui_core::translation_workflow_route::TranslationWorkflowSeed>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct ChannelResolutionPolicySetDetail {
    pub policy_set: ChannelResolutionPolicySetRecord,
    pub rules: Vec<ChannelResolutionRuleRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name_source: Option<ChannelNameDisplaySource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translation_resource:
        Option<rustok_ui_core::translation_workflow_route::TranslationWorkflowSeed>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct ChannelResolutionPolicySetRecord {
    pub id: String,
    pub tenant_id: String,
    pub slug: String,
    pub name: String,
    pub schema_version: i32,
    pub is_active: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct ChannelResolutionRuleRecord {
    pub id: String,
    pub policy_set_id: String,
    pub priority: i32,
    pub is_active: bool,
    pub action_channel_id: String,
    pub definition: ChannelResolutionRuleDefinitionRecord,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct ChannelResolutionRuleDefinitionRecord {
    pub predicates: Vec<ChannelResolutionPredicateRecord>,
    pub action: ChannelResolutionActionRecord,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", tag = "type", content = "value")]
pub enum ChannelResolutionPredicateRecord {
    HostEquals(String),
    HostSuffix(String),
    OAuthAppEquals(String),
    SurfaceIs(String),
    LocaleEquals(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum ChannelResolutionActionRecord {
    ResolveToChannel { channel_id: String },
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct ChannelRecord {
    pub id: String,
    pub tenant_id: String,
    pub slug: String,
    pub name: String,
    pub is_active: bool,
    pub is_default: bool,
    pub settings: Value,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct ChannelTargetRecord {
    pub id: String,
    pub channel_id: String,
    pub target_type: String,
    pub value: String,
    pub is_primary: bool,
    pub settings: Value,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct ChannelModuleBindingRecord {
    pub id: String,
    pub channel_id: String,
    pub module_slug: String,
    pub is_enabled: bool,
    pub settings: Value,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct ChannelOauthAppRecord {
    pub id: String,
    pub channel_id: String,
    pub oauth_app_id: String,
    pub role: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct AvailableModuleItem {
    pub slug: String,
    pub name: String,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct AvailableOauthAppItem {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub app_type: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct CreateChannelPayload {
    pub tenant_id: Option<String>,
    pub slug: String,
    pub name: String,
    pub settings: Option<Value>,
    /// Observed form locale, checked against (not substituted for) the request locale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_name_locale: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct ChannelNameEdit {
    pub locale: String,
    pub revision: Option<String>,
}

/// Patch payload for renaming a channel or replacing its settings.
///
/// The slug is intentionally absent: it is the immutable channel identity used by
/// consumers and persisted visibility relations.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
pub struct UpdateChannelPayload {
    pub name: Option<String>,
    pub settings: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_edit: Option<ChannelNameEdit>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct CreateChannelTargetPayload {
    pub target_type: String,
    pub value: String,
    pub is_primary: bool,
    pub settings: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<TargetWriteExpectation>,
}

/// Exact target state observed by an editor before submitting a write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetEditState {
    pub id: uuid::Uuid,
    pub target_type: String,
    pub value: String,
    pub is_primary: bool,
    pub settings: Value,
}

/// A creation observes no edited target; an update must observe that target.
/// Promotion additionally checks the observed primary identity (including none).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetWriteExpectation {
    pub target: Option<TargetEditState>,
    pub primary_id: Option<uuid::Uuid>,
}

/// Observed binding identity and state, compared under the owner write fence.
/// Missing is create-only; Existing cannot recreate a deleted association.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BindingExpectation<T> {
    Missing,
    Existing { id: uuid::Uuid, value: T },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleBindingState {
    pub is_enabled: bool,
    pub settings: Value,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct BindChannelModulePayload {
    pub module_slug: String,
    pub is_enabled: bool,
    pub settings: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<BindingExpectation<ModuleBindingState>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct BindChannelOauthAppPayload {
    pub oauth_app_id: String,
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<BindingExpectation<Option<String>>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct CreateResolutionPolicySetPayload {
    pub slug: String,
    pub name: String,
    pub is_active: bool,
    /// Observed form locale, checked against (not substituted for) the request locale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_name_locale: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct RenameResolutionPolicySetPayload {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_edit: Option<ChannelNameEdit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct CreateResolutionRulePayload {
    pub priority: i32,
    pub is_active: bool,
    pub action_channel_id: String,
    pub host_equals: Option<String>,
    pub host_suffix: Option<String>,
    pub oauth_app_id: Option<String>,
    pub surface: Option<String>,
    pub locale: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct PolicyRuleFieldEdit<T> {
    pub expected: T,
    pub value: T,
}

impl<T> PolicyRuleFieldEdit<T> {
    pub fn new(expected: T, value: T) -> Self {
        Self { expected, value }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct UpdateResolutionRulePayload {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<PolicyRuleFieldEdit<i32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_active: Option<PolicyRuleFieldEdit<bool>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_channel_id: Option<PolicyRuleFieldEdit<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_equals: Option<PolicyRuleFieldEdit<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_suffix: Option<PolicyRuleFieldEdit<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oauth_app_id: Option<PolicyRuleFieldEdit<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub surface: Option<PolicyRuleFieldEdit<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<PolicyRuleFieldEdit<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct ReorderResolutionRulesPayload {
    pub expected_rule_ids: Vec<String>,
    pub rule_ids: Vec<String>,
}
