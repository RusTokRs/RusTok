use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::error::{ChannelError, ChannelResult};
use crate::policy::{ChannelResolutionRuleDefinition, ResolutionAction, ResolutionPredicate};
use crate::resolution::TargetSurface;
use crate::status::ChannelStatus;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreateChannelInput {
    #[serde(default)]
    pub tenant_id: Uuid,
    pub slug: String,
    pub name: String,
    pub settings: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreateChannelRequest {
    pub slug: String,
    pub name: String,
    pub settings: Option<Value>,
    /// Observed form locale, checked against (not substituted for) the request locale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_name_locale: Option<String>,
}

pub fn create_channel_input(tenant_id: Uuid, input: CreateChannelRequest) -> CreateChannelInput {
    CreateChannelInput {
        tenant_id,
        slug: input.slug,
        name: input.name,
        settings: input.settings,
    }
}

impl From<CreateChannelInput> for CreateChannelRequest {
    fn from(input: CreateChannelInput) -> Self {
        Self {
            slug: input.slug,
            name: input.name,
            settings: input.settings,
            expected_name_locale: None,
        }
    }
}

/// Preconditions from the exact-language snapshot shown to an operator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelNameEdit {
    pub locale: String,
    /// Absent means the form saw no exact row for this locale.
    pub revision: Option<String>,
}

/// Patch payload for an existing channel.
///
/// Every field is optional: omitted fields keep their stored value, and an
/// explicitly empty `name` is rejected by the owner rather than silently ignored.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateChannelRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub settings: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_edit: Option<ChannelNameEdit>,
}

/// Owner-validated patch for an existing channel.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateChannelInput {
    pub name: Option<String>,
    pub settings: Option<Value>,
}

impl From<UpdateChannelRequest> for UpdateChannelInput {
    fn from(input: UpdateChannelRequest) -> Self {
        Self {
            name: input.name,
            settings: input.settings,
        }
    }
}

/// Request to activate or deactivate a channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetChannelActiveRequest {
    pub is_active: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreateChannelTargetInput {
    pub target_type: String,
    pub value: String,
    pub is_primary: bool,
    pub settings: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpdateChannelTargetInput {
    pub target_type: String,
    pub value: String,
    pub is_primary: bool,
    /// Omitted/null preserves the existing settings; an object replaces them.
    pub settings: Option<Value>,
}

/// Exact target state observed by an editor before submitting a write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetEditState {
    pub id: Uuid,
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
    pub primary_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreateChannelTargetRequest {
    #[serde(flatten)]
    pub input: CreateChannelTargetInput,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<TargetWriteExpectation>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpdateChannelTargetRequest {
    #[serde(flatten)]
    pub input: UpdateChannelTargetInput,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<TargetWriteExpectation>,
}

/// Observed binding identity and state, compared under the owner write fence.
/// Missing is create-only; Existing cannot recreate a deleted association.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BindingExpectation<T> {
    Missing,
    Existing { id: Uuid, value: T },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleBindingState {
    pub is_enabled: bool,
    pub settings: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BindChannelModuleInput {
    pub module_slug: String,
    pub is_enabled: bool,
    /// Omitted/null preserves an existing binding's settings, or defaults a new binding to {}.
    pub settings: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BindChannelOauthAppInput {
    pub oauth_app_id: Uuid,
    pub role: Option<String>,
}

/// Legacy requests without an expectation retain the explicit upsert contract.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BindChannelModuleRequest {
    #[serde(flatten)]
    pub input: BindChannelModuleInput,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<BindingExpectation<ModuleBindingState>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BindChannelOauthAppRequest {
    #[serde(flatten)]
    pub input: BindChannelOauthAppInput,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<BindingExpectation<Option<String>>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateChannelResolutionPolicySetInput {
    pub tenant_id: Uuid,
    pub slug: String,
    pub name: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateChannelResolutionRuleInput {
    pub priority: i32,
    pub is_active: bool,
    pub definition: ChannelResolutionRuleDefinition,
}

/// Compare-and-set values for one changed rule field. Text predicates use
/// an empty value to represent an absent predicate, including on clear.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelRuleFieldEdit<T> {
    pub expected: T,
    pub value: T,
}

impl<T> ChannelRuleFieldEdit<T> {
    pub fn new(expected: T, value: T) -> Self {
        Self { expected, value }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateChannelResolutionRuleInput {
    pub priority: Option<ChannelRuleFieldEdit<i32>>,
    pub is_active: Option<ChannelRuleFieldEdit<bool>>,
    pub action_channel_id: Option<ChannelRuleFieldEdit<Uuid>>,
    pub host_equals: Option<ChannelRuleFieldEdit<String>>,
    pub host_suffix: Option<ChannelRuleFieldEdit<String>>,
    pub oauth_app_id: Option<ChannelRuleFieldEdit<String>>,
    pub surface: Option<ChannelRuleFieldEdit<String>>,
    pub locale: Option<ChannelRuleFieldEdit<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReorderChannelResolutionRulesInput {
    /// Rule IDs in the order observed before the proposed move.
    pub expected_rule_ids: Vec<Uuid>,
    pub rule_ids: Vec<Uuid>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ChannelBootstrapRequest {
    pub channel_page: u32,
    pub policy_page: u32,
    pub channel_id: Option<Uuid>,
    pub policy_set_id: Option<Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelAdminPage {
    pub page: u32,
    pub per_page: u32,
    pub total: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelAdminOption {
    pub id: Uuid,
    pub slug: String,
    pub name: String,
}

/// Imported text with unknown language. Only the authenticated operator
/// catalog carries this projection; these values are never locale fallbacks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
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

/// Each detail list contains its page and at most one extra, tenant-scoped
/// selection from the URL. The totals count catalog entries, not pinned rows.
pub struct ChannelAdminCatalog {
    pub channels: Vec<ChannelDetailResponse>,
    pub channel_page: ChannelAdminPage,
    pub policy_sets: Vec<ChannelResolutionPolicySetDetailResponse>,
    pub policy_page: ChannelAdminPage,
    pub legacy_names: ChannelAdminLegacyNames,
    pub exact_names: ChannelAdminExactNames,
    pub channel_options: Vec<ChannelAdminOption>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelBootstrapResponse<C> {
    pub current_channel: Option<C>,
    pub channels: Vec<ChannelDetailResponse>,
    pub channel_page: ChannelAdminPage,
    pub policy_sets: Vec<ChannelResolutionPolicySetDetailResponse>,
    pub policy_page: ChannelAdminPage,
    pub legacy_names: ChannelAdminLegacyNames,
    #[serde(default)]
    pub exact_names: ChannelAdminExactNames,
    pub channel_options: Vec<ChannelAdminOption>,
    pub available_modules: Vec<AvailableChannelModuleItem>,
    pub oauth_apps: Vec<AvailableChannelOauthAppItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateResolutionPolicySetRequest {
    pub slug: String,
    pub name: String,
    pub is_active: bool,
    /// Observed form locale, checked against (not substituted for) the request locale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_name_locale: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenameResolutionPolicySetRequest {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_edit: Option<ChannelNameEdit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateResolutionRuleRequest {
    pub priority: i32,
    pub is_active: bool,
    pub action_channel_id: Uuid,
    pub host_equals: Option<String>,
    pub host_suffix: Option<String>,
    pub oauth_app_id: Option<Uuid>,
    pub surface: Option<String>,
    pub locale: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateResolutionRuleRequest {
    pub priority: Option<ChannelRuleFieldEdit<i32>>,
    pub is_active: Option<ChannelRuleFieldEdit<bool>>,
    pub action_channel_id: Option<ChannelRuleFieldEdit<Uuid>>,
    pub host_equals: Option<ChannelRuleFieldEdit<String>>,
    pub host_suffix: Option<ChannelRuleFieldEdit<String>>,
    pub oauth_app_id: Option<ChannelRuleFieldEdit<String>>,
    pub surface: Option<ChannelRuleFieldEdit<String>>,
    pub locale: Option<ChannelRuleFieldEdit<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReorderResolutionRulesRequest {
    /// Rule IDs in the order observed before the proposed move.
    pub expected_rule_ids: Vec<Uuid>,
    pub rule_ids: Vec<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvailableChannelModuleItem {
    pub slug: String,
    pub name: String,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvailableChannelOauthAppItem {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
    pub app_type: String,
    pub is_active: bool,
}

pub fn create_resolution_policy_set_input(
    tenant_id: Uuid,
    input: CreateResolutionPolicySetRequest,
) -> CreateChannelResolutionPolicySetInput {
    CreateChannelResolutionPolicySetInput {
        tenant_id,
        slug: input.slug,
        name: input.name,
        is_active: input.is_active,
    }
}

pub fn create_resolution_rule_input(
    input: CreateResolutionRuleRequest,
) -> ChannelResult<CreateChannelResolutionRuleInput> {
    let CreateResolutionRuleRequest {
        priority,
        is_active,
        action_channel_id,
        host_equals,
        host_suffix,
        oauth_app_id,
        surface,
        locale,
    } = input;
    let mut predicates = Vec::new();

    if let Some(host_equals) = normalize_optional_string(host_equals) {
        predicates.push(ResolutionPredicate::HostEquals(host_equals));
    }
    if let Some(host_suffix) = normalize_optional_string(host_suffix) {
        predicates.push(ResolutionPredicate::HostSuffix(host_suffix));
    }
    if let Some(oauth_app_id) = oauth_app_id {
        predicates.push(ResolutionPredicate::OAuthAppEquals(oauth_app_id));
    }
    if let Some(surface) = normalize_optional_string(surface) {
        let surface = parse_target_surface(surface.as_str())?;
        predicates.push(ResolutionPredicate::SurfaceIs(surface));
    }
    if let Some(locale) = normalize_optional_string(locale) {
        predicates.push(ResolutionPredicate::LocaleEquals(locale));
    }

    Ok(CreateChannelResolutionRuleInput {
        priority,
        is_active,
        // Validation is part of building the payload: the definition the caller
        // sees is exactly the normalized definition the owner stores.
        definition: ChannelResolutionRuleDefinition {
            predicates,
            action: ResolutionAction::ResolveToChannel {
                channel_id: action_channel_id,
            },
        }
        .validated()?,
    })
}

pub fn update_resolution_rule_input(
    input: UpdateResolutionRuleRequest,
) -> UpdateChannelResolutionRuleInput {
    UpdateChannelResolutionRuleInput {
        priority: input.priority,
        is_active: input.is_active,
        action_channel_id: input.action_channel_id,
        host_equals: normalize_optional_patch_string(input.host_equals),
        host_suffix: normalize_optional_patch_string(input.host_suffix),
        oauth_app_id: normalize_optional_patch_string(input.oauth_app_id),
        surface: normalize_optional_patch_string(input.surface),
        // Preserve the exact catalog observation for stale-edit checks,
        // including invalid stored locale values awaiting repair.
        locale: input
            .locale
            .map(|edit| ChannelRuleFieldEdit::new(edit.expected, edit.value.trim().to_lowercase())),
    }
}

fn normalize_optional_patch_string(
    edit: Option<ChannelRuleFieldEdit<String>>,
) -> Option<ChannelRuleFieldEdit<String>> {
    edit.map(|edit| {
        ChannelRuleFieldEdit::new(
            edit.expected.trim().to_lowercase(),
            edit.value.trim().to_lowercase(),
        )
    })
}

fn parse_target_surface(surface: &str) -> ChannelResult<TargetSurface> {
    match surface {
        "http" => Ok(TargetSurface::Http),
        other => Err(ChannelError::Validation(format!(
            "Unsupported surface `{other}`; only `http` is currently supported"
        ))),
    }
}

fn normalize_optional_string(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_lowercase())
        .filter(|value| !value.is_empty())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelResponse {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub slug: String,
    pub name: String,
    pub is_active: bool,
    pub is_default: bool,
    /// Publication state derived from `is_active`; it is never stored separately.
    pub status: ChannelStatus,
    pub settings: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelTargetResponse {
    pub id: Uuid,
    pub channel_id: Uuid,
    pub target_type: String,
    pub value: String,
    pub is_primary: bool,
    pub settings: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelModuleBindingResponse {
    pub id: Uuid,
    pub channel_id: Uuid,
    pub module_slug: String,
    pub is_enabled: bool,
    pub settings: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelOauthAppResponse {
    pub id: Uuid,
    pub channel_id: Uuid,
    pub oauth_app_id: Uuid,
    pub role: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelResolutionPolicySetResponse {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub slug: String,
    pub name: String,
    pub schema_version: i32,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelResolutionRuleResponse {
    pub id: Uuid,
    pub policy_set_id: Uuid,
    pub priority: i32,
    pub is_active: bool,
    pub action_channel_id: Uuid,
    pub definition: ChannelResolutionRuleDefinition,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Source of a rendered name; this is presentation metadata, not an editable value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChannelNameDisplaySource {
    Translation { locale: String },
    Slug,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelResolutionPolicySetDetailResponse {
    pub policy_set: ChannelResolutionPolicySetResponse,
    pub rules: Vec<ChannelResolutionRuleResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name_source: Option<ChannelNameDisplaySource>,
    /// Owner identity for the Translation workflow; absent in older payloads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translation_resource: Option<rustok_translation_targets::TranslationResourceIdentity>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelDetailResponse {
    pub channel: ChannelResponse,
    pub targets: Vec<ChannelTargetResponse>,
    pub module_bindings: Vec<ChannelModuleBindingResponse>,
    pub oauth_apps: Vec<ChannelOauthAppResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name_source: Option<ChannelNameDisplaySource>,
    /// Owner identity for the Translation workflow; absent in older payloads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translation_resource: Option<rustok_translation_targets::TranslationResourceIdentity>,
}

#[cfg(test)]
mod tests {
    use super::{
        CreateResolutionRuleRequest, UpdateResolutionRuleRequest, create_resolution_rule_input,
        update_resolution_rule_input,
    };
    use crate::{ResolutionPredicate, TargetSurface};
    use uuid::Uuid;

    #[test]
    fn target_request_wire_accepts_legacy_and_observed_state() {
        use super::{
            CreateChannelTargetRequest, TargetEditState, TargetWriteExpectation,
            UpdateChannelTargetRequest,
        };
        use serde_json::json;

        let legacy: CreateChannelTargetRequest = serde_json::from_value(json!({
            "target_type": "web_domain", "value": "shop.example.test", "is_primary": true
        }))
        .unwrap();
        assert!(legacy.expected.is_none());

        let create: CreateChannelTargetRequest = serde_json::from_value(json!({
            "target_type": "web_domain", "value": "shop.example.test", "is_primary": true,
            "expected": {"target": null, "primary_id": null}
        }))
        .unwrap();
        assert_eq!(
            create.expected,
            Some(TargetWriteExpectation {
                target: None,
                primary_id: None,
            })
        );
        let id = Uuid::from_u128(1);
        let primary_id = Uuid::from_u128(2);
        let edit: UpdateChannelTargetRequest = serde_json::from_value(json!({
            "target_type": "web_domain", "value": "new.example.test", "is_primary": true,
            "expected": {"primary_id": primary_id, "target": {
                "id": id, "target_type": "web_domain", "value": "old.example.test",
                "is_primary": false, "settings": {"key": "value"}
            }}
        }))
        .unwrap();
        assert_eq!(
            edit.expected,
            Some(TargetWriteExpectation {
                target: Some(TargetEditState {
                    id,
                    target_type: "web_domain".into(),
                    value: "old.example.test".into(),
                    is_primary: false,
                    settings: json!({"key": "value"}),
                }),
                primary_id: Some(primary_id),
            })
        );
    }

    #[test]
    fn binding_request_wire_accepts_legacy_and_observed_state() {
        use super::{
            BindChannelModuleRequest, BindChannelOauthAppRequest, BindingExpectation,
            ModuleBindingState,
        };
        use serde_json::json;

        let legacy: BindChannelModuleRequest = serde_json::from_value(json!({
            "module_slug": "pages", "is_enabled": true
        }))
        .unwrap();
        assert!(legacy.expected.is_none());
        assert!(legacy.input.settings.is_none());
        let id = Uuid::from_u128(1);
        let edit: BindChannelModuleRequest = serde_json::from_value(json!({
            "module_slug": "pages", "is_enabled": false,
            "expected": {"kind": "existing", "id": id, "value": {
                "is_enabled": true, "settings": {"key": "value"}
            }}
        }))
        .unwrap();
        assert_eq!(
            edit.expected,
            Some(BindingExpectation::Existing {
                id,
                value: ModuleBindingState {
                    is_enabled: true,
                    settings: json!({"key": "value"}),
                },
            })
        );
        let create: BindChannelOauthAppRequest = serde_json::from_value(json!({
            "oauth_app_id": id, "role": null, "expected": {"kind": "missing"}
        }))
        .unwrap();
        assert_eq!(create.expected, Some(BindingExpectation::Missing));
        let edit: BindChannelOauthAppRequest = serde_json::from_value(json!({
            "oauth_app_id": id, "role": "reader",
            "expected": {"kind": "existing", "id": id, "value": null}
        }))
        .unwrap();
        assert_eq!(
            edit.expected,
            Some(BindingExpectation::Existing { id, value: None })
        );
    }

    #[test]
    fn create_resolution_rule_input_returns_normalized_predicates() {
        let channel_id = Uuid::new_v4();
        let payload = create_resolution_rule_input(CreateResolutionRuleRequest {
            priority: 30,
            is_active: true,
            action_channel_id: channel_id,
            host_equals: Some(" SHOP.EXAMPLE.TEST ".to_string()),
            host_suffix: None,
            oauth_app_id: None,
            surface: Some("http".to_string()),
            locale: Some(" RU_BY ".to_string()),
        })
        .expect("definition should be valid");

        assert_eq!(payload.priority, 30);
        assert!(payload.is_active);
        assert_eq!(
            payload.definition.predicates,
            vec![
                ResolutionPredicate::HostEquals("shop.example.test".to_string()),
                ResolutionPredicate::SurfaceIs(TargetSurface::Http),
                ResolutionPredicate::LocaleEquals("ru-by".to_string()),
            ]
        );
    }

    #[test]
    fn create_resolution_rule_input_rejects_unsupported_surface() {
        let error = create_resolution_rule_input(CreateResolutionRuleRequest {
            priority: 10,
            is_active: true,
            action_channel_id: Uuid::new_v4(),
            host_equals: Some("shop.example.test".to_string()),
            host_suffix: None,
            oauth_app_id: None,
            surface: Some("grpc".to_string()),
            locale: None,
        })
        .expect_err("unsupported surface should be rejected");

        assert!(error.to_string().contains("Unsupported surface"));
    }

    #[test]
    fn update_resolution_rule_input_normalizes_edits_but_preserves_observed_locale() {
        let request: UpdateResolutionRuleRequest = serde_json::from_value(serde_json::json!({
            "priority": {"expected": 10, "value": 40},
            "host_equals": {"expected": " OLD.EXAMPLE.TEST ", "value": " SHOP.EXAMPLE.TEST "},
            "host_suffix": {"expected": "example.test", "value": "  "},
            "surface": {"expected": "", "value": " HTTP "},
            "locale": {"expected": " UND ", "value": " EN_US "}
        }))
        .unwrap();
        let payload = update_resolution_rule_input(request);
        assert_eq!(
            payload.priority,
            Some(super::ChannelRuleFieldEdit::new(10, 40))
        );
        assert_eq!(
            payload.host_equals,
            Some(super::ChannelRuleFieldEdit::new(
                "old.example.test".into(),
                "shop.example.test".into()
            ))
        );
        assert_eq!(
            payload.host_suffix,
            Some(super::ChannelRuleFieldEdit::new(
                "example.test".into(),
                String::new()
            ))
        );
        assert_eq!(payload.is_active, None);
        assert_eq!(payload.surface.unwrap().value, "http");
        assert_eq!(
            payload.locale,
            Some(super::ChannelRuleFieldEdit::new(
                " UND ".into(),
                "en_us".into()
            ))
        );
        assert!(
            serde_json::from_value::<UpdateResolutionRuleRequest>(
                serde_json::json!({"priority": 50})
            )
            .is_err()
        );
    }

    #[test]
    fn create_channel_request_converts_to_create_channel_input() {
        let tenant_id = Uuid::new_v4();
        let request: super::CreateChannelRequest = serde_json::from_str(
            r#"{"slug":"main","name":"Main Channel","settings":{"currency":"RUB"}}"#,
        )
        .expect("valid JSON for CreateChannelRequest");

        assert_eq!(request.slug, "main");
        assert_eq!(request.name, "Main Channel");
        assert!(request.settings.is_some());

        let input = super::create_channel_input(tenant_id, request.clone());
        assert_eq!(input.tenant_id, tenant_id);
        assert_eq!(input.slug, "main");
        assert_eq!(input.name, "Main Channel");

        let converted_back: super::CreateChannelRequest = input.into();
        assert_eq!(converted_back.slug, "main");
        assert_eq!(converted_back.name, "Main Channel");
    }

    #[test]
    fn create_channel_input_deserializes_with_default_tenant_id_when_omitted() {
        let input: super::CreateChannelInput =
            serde_json::from_str(r#"{"slug":"retail","name":"Retail"}"#)
                .expect("omitted tenant_id defaults cleanly");

        assert_eq!(input.tenant_id, Uuid::nil());
        assert_eq!(input.slug, "retail");
        assert_eq!(input.name, "Retail");
        assert!(input.settings.is_none());
    }
}

impl ChannelDetailResponse {
    /// During retirement, fail closed if code is started against unresolved
    /// historical module policy. This is an upgrade guard, not a module gate.
    pub fn require_retired_module_policy(&self) -> crate::ChannelResult<()> {
        if self
            .module_bindings
            .iter()
            .any(|binding| !binding.is_enabled || binding.settings != serde_json::json!({}))
        {
            return Err(crate::ChannelError::Conflict(
                "Legacy Channel module policy requires operator review before retirement".into(),
            ));
        }
        Ok(())
    }
}
