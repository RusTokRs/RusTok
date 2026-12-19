//! Framework-agnostic helpers for the channel admin FFA boundary.
//!
//! This module owns small state/query policies that should stay reusable by
//! future host adapters instead of being embedded in a framework render layer.

use crate::model::{
    ChannelAdminBootstrap, ChannelAdminBootstrapRequest, ChannelAdminOption, ChannelAdminPage,
    ChannelResolutionPolicySetDetail, ChannelResolutionPredicateRecord,
    ChannelResolutionRuleRecord, CreateResolutionRulePayload, PolicyRuleFieldEdit,
    ReorderResolutionRulesPayload, UpdateChannelPayload, UpdateResolutionRulePayload,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CreateNameScope {
    pub(crate) auth_generation: u64,
    pub(crate) tenant: Option<String>,
    pub(crate) locale: String,
}

/// A retained catalog belongs to the ready Auth generation and tenant that loaded it.
pub(crate) fn catalog_scope_matches(
    loaded_generation: Option<u64>,
    loaded_tenant: Option<&str>,
    current_generation: Option<u64>,
    current_tenant: Option<&str>,
) -> bool {
    current_generation.is_some()
        && loaded_generation == current_generation
        && loaded_tenant == current_tenant
}

/// Identity of a catalog observation used to admit a single operator command.
/// A refresh or different selection invalidates the observation even within one tenant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CatalogStamp {
    pub(crate) generation: u64,
    pub(crate) tenant: Option<String>,
    pub(crate) refresh: u64,
    pub(crate) request: ChannelAdminBootstrapRequest,
}

impl CatalogStamp {
    pub(crate) fn same_scope(&self, generation: Option<u64>, tenant: Option<&str>) -> bool {
        catalog_scope_matches(
            Some(self.generation),
            self.tenant.as_deref(),
            generation,
            tenant,
        )
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum CreateNameDraft {
    #[default]
    Empty,
    Unbound,
    Bound(CreateNameScope),
}

impl CreateNameDraft {
    pub(crate) fn observe(&mut self, text: &str, scope: Option<CreateNameScope>) {
        if text.trim().is_empty() {
            *self = Self::Empty;
        } else if matches!(self, Self::Empty) {
            *self = scope.map_or(Self::Unbound, Self::Bound);
        }
    }

    pub(crate) fn bound(&self) -> Option<&CreateNameScope> {
        match self {
            Self::Bound(scope) => Some(scope),
            Self::Empty | Self::Unbound => None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum MissingNameDisplay<'a> {
    Translation(&'a str),
    Slug,
    Unspecified,
}

/// Exact editable data and presentation are independent. Do not infer the
/// translation language from the text, tenant default, or interface language.
pub(crate) fn missing_name_display<'a>(
    editable_locale: &str,
    has_exact_name: bool,
    displayed_source: Option<&'a crate::model::ChannelNameDisplaySource>,
) -> Option<MissingNameDisplay<'a>> {
    if editable_locale.is_empty() || has_exact_name {
        return None;
    }
    use crate::model::ChannelNameDisplaySource;
    match displayed_source {
        // A concurrent refresh may see an exact display row after an earlier
        // read found no editable row. Do not describe that display as fallback.
        Some(ChannelNameDisplaySource::Translation { locale }) if locale == editable_locale => None,
        Some(ChannelNameDisplaySource::Translation { locale }) => {
            Some(MissingNameDisplay::Translation(locale))
        }
        Some(ChannelNameDisplaySource::Slug) => Some(MissingNameDisplay::Slug),
        None => Some(MissingNameDisplay::Unspecified),
    }
}

pub(crate) fn missing_name_translation_target(
    editable_locale: &str,
    has_exact_name: bool,
    displayed_source: Option<&crate::model::ChannelNameDisplaySource>,
    resource: Option<&rustok_ui_core::translation_workflow_route::TranslationWorkflowSeed>,
) -> Option<rustok_ui_core::translation_workflow_route::TranslationWorkflowSeed> {
    if matches!(
        missing_name_display(editable_locale, has_exact_name, displayed_source),
        Some(MissingNameDisplay::Translation(_))
    ) {
        resource.cloned()
    } else {
        None
    }
}

pub(crate) fn policy_set_rename_payload(
    name: &str,
    name_edit: crate::model::ChannelNameEdit,
) -> Option<crate::model::RenameResolutionPolicySetPayload> {
    rustok_ui_core::normalize_ui_text(name).map(|name| {
        crate::model::RenameResolutionPolicySetPayload {
            name,
            name_edit: Some(name_edit),
        }
    })
}

pub(crate) fn admin_bootstrap_request(
    channel_page: u32,
    policy_page: u32,
    channel_id: Option<&str>,
    policy_set_id: Option<&str>,
) -> ChannelAdminBootstrapRequest {
    let parse_id = |id: Option<&str>| {
        id.and_then(|id| uuid::Uuid::parse_str(id.trim()).ok())
            .filter(|id| !id.is_nil())
    };
    ChannelAdminBootstrapRequest {
        channel_page,
        policy_page,
        channel_id: parse_id(channel_id),
        policy_set_id: parse_id(policy_set_id),
    }
}

pub(crate) fn admin_pagination(page: ChannelAdminPage) -> rustok_ui_core::UiPaginationState {
    rustok_ui_core::UiPaginationState::new(page.page, page.per_page, Some(page.total))
}

pub(crate) fn selection_matches(record_id: &str, selected: &str) -> bool {
    let selected = selected.trim();
    record_id == selected
        || uuid::Uuid::parse_str(selected)
            .is_ok_and(|id| uuid::Uuid::parse_str(record_id).is_ok_and(|record| record == id))
}

/// Returns whether a URL-selected channel id is still present in the current
/// admin bootstrap payload.
pub(crate) fn channel_selection_exists(
    bootstrap: &ChannelAdminBootstrap,
    channel_id: &str,
) -> bool {
    bootstrap
        .channels
        .iter()
        .any(|channel| selection_matches(&channel.channel.id, channel_id))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChannelPolicySelectionCleanup {
    None,
    ClearRule,
    ClearPolicySetAndRule,
}

pub(crate) fn channel_policy_selection_cleanup(
    policy_sets: &[ChannelResolutionPolicySetDetail],
    selected_policy_set_id: Option<&str>,
    selected_policy_rule_id: Option<&str>,
) -> ChannelPolicySelectionCleanup {
    let selected_policy_set_id = selected_policy_set_id
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let selected_policy_rule_id = selected_policy_rule_id
        .map(str::trim)
        .filter(|value| !value.is_empty());

    let Some(policy_set_id) = selected_policy_set_id else {
        return if selected_policy_rule_id.is_some() {
            ChannelPolicySelectionCleanup::ClearRule
        } else {
            ChannelPolicySelectionCleanup::None
        };
    };

    let Some(policy_set) = policy_sets
        .iter()
        .find(|policy_set| selection_matches(&policy_set.policy_set.id, policy_set_id))
    else {
        return ChannelPolicySelectionCleanup::ClearPolicySetAndRule;
    };

    match selected_policy_rule_id {
        Some(rule_id)
            if !policy_set
                .rules
                .iter()
                .any(|rule| selection_matches(&rule.id, rule_id)) =>
        {
            ChannelPolicySelectionCleanup::ClearRule
        }
        _ => ChannelPolicySelectionCleanup::None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PolicyRuleFormState {
    pub priority: i32,
    pub is_active: bool,
    pub action_channel_id: String,
    pub host_equals: String,
    pub host_suffix: String,
    pub oauth_app_id: String,
    pub surface: String,
    pub locale: String,
}

impl PolicyRuleFormState {
    pub(crate) fn create_payload(&self) -> CreateResolutionRulePayload {
        CreateResolutionRulePayload {
            priority: self.priority,
            is_active: self.is_active,
            action_channel_id: self.action_channel_id.clone(),
            host_equals: normalized_optional_text(&self.host_equals),
            host_suffix: normalized_optional_text(&self.host_suffix),
            oauth_app_id: normalized_optional_text(&self.oauth_app_id),
            surface: normalized_optional_text(&self.surface),
            locale: normalized_optional_text(&self.locale),
        }
    }

    pub(crate) fn update_payload(&self, before: &Self) -> Option<UpdateResolutionRulePayload> {
        fn changed_text(before: &str, after: &str) -> Option<PolicyRuleFieldEdit<String>> {
            let before = before.trim();
            let after = after.trim();
            // The wire contract distinguishes leaving a predicate untouched
            // (None) from clearing it (Some with an empty string).
            (before != after).then(|| PolicyRuleFieldEdit::new(before.to_owned(), after.to_owned()))
        }

        let patch = UpdateResolutionRulePayload {
            priority: (self.priority != before.priority)
                .then_some(PolicyRuleFieldEdit::new(before.priority, self.priority)),
            is_active: (self.is_active != before.is_active)
                .then_some(PolicyRuleFieldEdit::new(before.is_active, self.is_active)),
            action_channel_id: changed_text(&before.action_channel_id, &self.action_channel_id),
            host_equals: changed_text(&before.host_equals, &self.host_equals),
            host_suffix: changed_text(&before.host_suffix, &self.host_suffix),
            oauth_app_id: changed_text(&before.oauth_app_id, &self.oauth_app_id),
            surface: changed_text(&before.surface, &self.surface),
            // Keep the observed spelling even for an invalid stored locale.
            // Only the requested replacement is trimmed.
            locale: (before.locale != self.locale).then(|| {
                PolicyRuleFieldEdit::new(before.locale.clone(), self.locale.trim().to_owned())
            }),
        };
        (patch != UpdateResolutionRulePayload::default()).then_some(patch)
    }
}

fn normalized_optional_text(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

/// Creation offers only unbound identities. Editing retains the existing key
/// even if its descriptor is no longer available in the catalog.
pub(crate) fn binding_form_options(
    available: &[(String, String)],
    bound: &[String],
    editing: Option<&str>,
) -> Vec<(String, String)> {
    if let Some(key) = editing {
        if !bound.iter().any(|value| value == key) {
            return Vec::new();
        }
        return vec![
            available
                .iter()
                .find(|(value, _)| value == key)
                .cloned()
                .unwrap_or_else(|| (key.to_owned(), key.to_owned())),
        ];
    }
    available
        .iter()
        .filter(|(key, _)| !key.is_empty() && !bound.contains(key))
        .cloned()
        .collect()
}

pub(crate) fn module_binding_expectation(
    editing: Option<&str>,
    bindings: &[crate::model::ChannelModuleBindingRecord],
) -> Option<crate::model::BindingExpectation<crate::model::ModuleBindingState>> {
    use crate::model::BindingExpectation;
    let Some(key) = editing else {
        return Some(BindingExpectation::Missing);
    };
    let row = bindings.iter().find(|row| row.module_slug == key)?;
    module_binding_edit_state(row)
}

pub(crate) fn module_binding_edit_state(
    row: &crate::model::ChannelModuleBindingRecord,
) -> Option<crate::model::BindingExpectation<crate::model::ModuleBindingState>> {
    use crate::model::{BindingExpectation, ModuleBindingState};
    Some(BindingExpectation::Existing {
        id: uuid::Uuid::parse_str(&row.id).ok()?,
        value: ModuleBindingState {
            is_enabled: row.is_enabled,
            settings: row.settings.clone(),
        },
    })
}

pub(crate) fn oauth_binding_expectation(
    editing: Option<&str>,
    bindings: &[crate::model::ChannelOauthAppRecord],
) -> Option<crate::model::BindingExpectation<Option<String>>> {
    use crate::model::BindingExpectation;
    let Some(key) = editing else {
        return Some(BindingExpectation::Missing);
    };
    let row = bindings.iter().find(|row| row.oauth_app_id == key)?;
    oauth_binding_edit_state(row)
}

pub(crate) fn oauth_binding_edit_state(
    row: &crate::model::ChannelOauthAppRecord,
) -> Option<crate::model::BindingExpectation<Option<String>>> {
    use crate::model::BindingExpectation;
    Some(BindingExpectation::Existing {
        id: uuid::Uuid::parse_str(&row.id).ok()?,
        value: row.role.clone(),
    })
}

/// Do not submit an empty, stale or already-bound create selection, even
/// when the form is submitted without using its disabled button.
pub(crate) fn binding_form_key(
    options: &[(String, String)],
    editing: Option<&str>,
    selected: &str,
) -> Option<String> {
    let key = editing.unwrap_or(selected);
    options
        .iter()
        .any(|(value, _)| value == key)
        .then(|| key.to_owned())
}

pub(crate) fn target_edit_state(
    row: &crate::model::ChannelTargetRecord,
) -> Option<crate::model::TargetEditState> {
    Some(crate::model::TargetEditState {
        id: uuid::Uuid::parse_str(&row.id).ok()?,
        target_type: row.target_type.clone(),
        value: row.value.clone(),
        is_primary: row.is_primary,
        settings: row.settings.clone(),
    })
}

pub(crate) fn target_write_expectation(
    editing: Option<&str>,
    targets: &[crate::model::ChannelTargetRecord],
) -> Option<crate::model::TargetWriteExpectation> {
    use crate::model::TargetWriteExpectation;
    let primary_id = match targets.iter().find(|row| row.is_primary) {
        Some(row) => Some(uuid::Uuid::parse_str(&row.id).ok()?),
        None => None,
    };
    let target = match editing {
        Some(id) => {
            let row = targets.iter().find(|row| row.id == id)?;
            Some(target_edit_state(row)?)
        }
        None => None,
    };
    Some(TargetWriteExpectation { target, primary_id })
}

/// Suggest a primary target only for the first attachment. Adding another
/// surface must not implicitly replace the existing primary.
pub(crate) fn new_target_defaults_to_primary(target_count: usize) -> bool {
    target_count == 0
}

/// Owner command and operator copy implied by a channel's activation state.
///
/// The lifecycle toggle is a state transition, not a view detail: which command to
/// send, which label to show and which feedback to report are derived here so the
/// Leptos adapter only binds values and never re-derives the transition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ChannelLifecycleToggle {
    pub(crate) next_is_active: bool,
    pub(crate) label_key: &'static str,
    pub(crate) label_fallback: &'static str,
    pub(crate) feedback_key: &'static str,
    pub(crate) feedback_fallback: &'static str,
}

pub(crate) fn channel_lifecycle_toggle(is_active: bool) -> ChannelLifecycleToggle {
    if is_active {
        ChannelLifecycleToggle {
            next_is_active: false,
            label_key: "channel.card.deactivate",
            label_fallback: "Deactivate",
            feedback_key: "channel.feedback.deactivated",
            feedback_fallback: "Channel `{slug}` is now inactive and no longer resolves.",
        }
    } else {
        ChannelLifecycleToggle {
            next_is_active: true,
            label_key: "channel.card.activate",
            label_fallback: "Activate",
            feedback_key: "channel.feedback.activated",
            feedback_fallback: "Channel `{slug}` is active again.",
        }
    }
}

/// Localized badge copy for a channel's publication state.
///
/// The admin never renders the raw wire value (`active`/`inactive`) and never keeps
/// its own copy of the state: `is_active` is the only fact, and the label is derived
/// from it in the same place that derives the lifecycle transition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ChannelStatusBadge {
    pub(crate) label_key: &'static str,
    pub(crate) label_fallback: &'static str,
}

pub(crate) fn channel_status_badge(is_active: bool) -> ChannelStatusBadge {
    if is_active {
        ChannelStatusBadge {
            label_key: "channel.card.statusActive",
            label_fallback: "Active",
        }
    } else {
        ChannelStatusBadge {
            label_key: "channel.card.statusInactive",
            label_fallback: "Inactive",
        }
    }
}

/// Operator copy reported after a lifecycle write that carries no extra payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ChannelLifecycleFeedback {
    pub(crate) feedback_key: &'static str,
    pub(crate) feedback_fallback: &'static str,
}

/// Feedback for the confirmed delete action.
pub(crate) const CHANNEL_DELETE_FEEDBACK: ChannelLifecycleFeedback = ChannelLifecycleFeedback {
    feedback_key: "channel.feedback.deleted",
    feedback_fallback: "Channel `{slug}` was deleted.",
};

/// Owner command produced by the inline rename form.
///
/// Renaming is the only lifecycle write with user input, so its validation, the
/// `UpdateChannelPayload` it becomes and the feedback it reports are derived here.
/// The adapter holds the draft and calls the transport; it decides none of this.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ChannelRenameCommand {
    pub(crate) payload: UpdateChannelPayload,
    pub(crate) feedback_key: &'static str,
    pub(crate) feedback_fallback: &'static str,
}

/// Message an adapter should show when a form value cannot become a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ChannelFormMessage {
    pub(crate) key: &'static str,
    pub(crate) fallback: &'static str,
}

pub(crate) fn channel_rename_command(
    raw_name: &str,
    name_edit: crate::model::ChannelNameEdit,
) -> Result<ChannelRenameCommand, ChannelFormMessage> {
    let name = raw_name.trim();
    if name.is_empty() {
        return Err(ChannelFormMessage {
            key: "channel.error.nameRequired",
            fallback: "Channel name must not be empty",
        });
    }

    Ok(ChannelRenameCommand {
        payload: UpdateChannelPayload {
            name: Some(name.to_string()),
            settings: None,
            name_edit: Some(name_edit),
        },
        feedback_key: "channel.feedback.renamed",
        feedback_fallback: "Channel `{slug}` was renamed.",
    })
}

pub(crate) fn policy_rule_active_update_payload(is_active: bool) -> UpdateResolutionRulePayload {
    UpdateResolutionRulePayload {
        is_active: Some(PolicyRuleFieldEdit::new(!is_active, is_active)),
        ..Default::default()
    }
}

pub(crate) fn policy_rule_create_form_state(
    rules: &[ChannelResolutionRuleRecord],
    channels: &[ChannelAdminOption],
) -> PolicyRuleFormState {
    PolicyRuleFormState {
        priority: rules
            .last()
            .map(|rule| rule.priority.saturating_add(10))
            .unwrap_or(10),
        is_active: true,
        action_channel_id: channels
            .first()
            .map(|channel| channel.id.clone())
            .unwrap_or_default(),
        host_equals: String::new(),
        host_suffix: String::new(),
        oauth_app_id: String::new(),
        surface: "http".to_string(),
        locale: String::new(),
    }
}

pub(crate) fn policy_rule_edit_form_state(
    rule: &ChannelResolutionRuleRecord,
) -> PolicyRuleFormState {
    let mut state = PolicyRuleFormState {
        priority: rule.priority,
        is_active: rule.is_active,
        action_channel_id: rule.action_channel_id.clone(),
        host_equals: String::new(),
        host_suffix: String::new(),
        oauth_app_id: String::new(),
        surface: String::new(),
        locale: String::new(),
    };

    for predicate in &rule.definition.predicates {
        match predicate {
            ChannelResolutionPredicateRecord::HostEquals(value) => {
                state.host_equals = value.clone()
            }
            ChannelResolutionPredicateRecord::HostSuffix(value) => {
                state.host_suffix = value.clone()
            }
            ChannelResolutionPredicateRecord::OAuthAppEquals(value) => {
                state.oauth_app_id = value.clone()
            }
            ChannelResolutionPredicateRecord::SurfaceIs(value) => state.surface = value.clone(),
            ChannelResolutionPredicateRecord::LocaleEquals(value) => state.locale = value.clone(),
        }
    }

    state
}

pub(crate) fn reorder_policy_rule_ids(
    rule_ids: &[String],
    index: usize,
    move_up: bool,
) -> Option<Vec<String>> {
    if move_up {
        if index == 0 || index >= rule_ids.len() {
            return None;
        }
    } else if index
        .checked_add(1)
        .is_none_or(|next| next >= rule_ids.len())
    {
        return None;
    }

    let mut reordered = rule_ids.to_vec();
    if move_up {
        reordered.swap(index, index - 1);
    } else {
        reordered.swap(index, index + 1);
    }
    Some(reordered)
}

pub(crate) fn policy_rule_reorder_payload(
    rule_ids: &[String],
    index: usize,
    move_up: bool,
) -> Option<ReorderResolutionRulesPayload> {
    let proposed = reorder_policy_rule_ids(rule_ids, index, move_up)?;
    Some(ReorderResolutionRulesPayload {
        expected_rule_ids: rule_ids.to_vec(),
        rule_ids: proposed,
    })
}

/// Which workspace of the Channel admin the route subpath names.
///
/// The module declares `targets` and `apps` as child pages, and the host renders
/// one module component for all of them. Before this dispatch every subpath
/// rendered the identical stacked page, so both navigation entries were labels
/// without a destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelAdminSection {
    /// Landing workspace: every channel with all of its sections.
    Channels,
    /// Targets across all channels.
    Targets,
    /// Bound OAuth applications across all channels.
    Apps,
}

impl ChannelAdminSection {
    /// The `data-` value the root renders, so the active workspace is visible
    /// in the DOM and assertable without parsing markup.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Channels => "channels",
            Self::Targets => "targets",
            Self::Apps => "apps",
        }
    }

    pub(crate) fn shows_targets(self) -> bool {
        matches!(self, Self::Channels | Self::Targets)
    }

    pub(crate) fn shows_modules(self) -> bool {
        matches!(self, Self::Channels)
    }

    pub(crate) fn shows_oauth_apps(self) -> bool {
        matches!(self, Self::Channels | Self::Apps)
    }
}

/// Map a route subpath onto the workspace it names.
///
/// Unknown and nested subpaths fall back to the landing workspace: a stale
/// bookmark renders the module instead of an empty page.
pub fn channel_admin_section_for_subpath(subpath: Option<&str>) -> ChannelAdminSection {
    let Some(subpath) = subpath else {
        return ChannelAdminSection::Channels;
    };
    match subpath.trim_matches('/').split('/').next().unwrap_or("") {
        "targets" => ChannelAdminSection::Targets,
        "apps" => ChannelAdminSection::Apps,
        _ => ChannelAdminSection::Channels,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        ChannelAdminBootstrap, ChannelDetail, ChannelRecord, ChannelResolutionActionRecord,
        ChannelResolutionPolicySetDetail, ChannelResolutionPolicySetRecord,
        ChannelResolutionPredicateRecord, ChannelResolutionRuleDefinitionRecord,
        ChannelResolutionRuleRecord,
    };

    #[test]
    fn binding_creation_and_editing_have_distinct_choices() {
        let available = vec![("a".into(), "Alpha".into()), ("b".into(), "Beta".into())];
        let bound = vec!["a".into(), "retired".into()];
        let create = binding_form_options(&available, &bound, None);
        assert_eq!(create, vec![("b".into(), "Beta".into())]);
        assert_eq!(binding_form_key(&create, None, "a"), None);
        assert_eq!(binding_form_key(&create, None, ""), None);
        assert_eq!(binding_form_key(&create, None, "b").as_deref(), Some("b"));
        let edit = binding_form_options(&available, &bound, Some("a"));
        assert_eq!(edit, vec![("a".into(), "Alpha".into())]);
        assert_eq!(
            binding_form_key(&edit, Some("a"), "b").as_deref(),
            Some("a")
        );
        let retired = binding_form_options(&available, &bound, Some("retired"));
        assert_eq!(retired, vec![("retired".into(), "retired".into())]);
        assert!(binding_form_options(&available, &bound, Some("missing")).is_empty());
        let all_bound = vec!["a".into(), "b".into()];
        assert!(binding_form_options(&available, &all_bound, None).is_empty());
        assert_eq!(binding_form_options(&available, &[], None), available);
    }

    #[test]
    fn target_write_expectation_preserves_exact_observed_state() {
        use crate::model::{ChannelTargetRecord, TargetEditState, TargetWriteExpectation};
        use serde_json::json;
        let id = uuid::Uuid::from_u128(1);
        let primary = uuid::Uuid::from_u128(2);
        let row = |id: uuid::Uuid, is_primary| ChannelTargetRecord {
            id: id.to_string(),
            channel_id: uuid::Uuid::from_u128(3).to_string(),
            target_type: "mobile_app".into(),
            value: "App.Example".into(),
            is_primary,
            settings: json!({"owner": "value"}),
            created_at: String::new(),
            updated_at: String::new(),
        };
        let targets = vec![row(id, false), row(primary, true)];
        assert_eq!(
            target_write_expectation(None, &targets),
            Some(TargetWriteExpectation {
                target: None,
                primary_id: Some(primary),
            })
        );
        assert_eq!(
            target_write_expectation(Some(&id.to_string()), &targets),
            Some(TargetWriteExpectation {
                target: Some(TargetEditState {
                    id,
                    target_type: "mobile_app".into(),
                    value: "App.Example".into(),
                    is_primary: false,
                    settings: json!({"owner": "value"}),
                }),
                primary_id: Some(primary),
            })
        );
        assert!(target_write_expectation(Some("missing"), &targets).is_none());
        assert_eq!(
            target_write_expectation(None, &[]),
            Some(TargetWriteExpectation {
                target: None,
                primary_id: None,
            })
        );
    }

    #[test]
    fn only_the_first_target_defaults_to_primary() {
        assert!(new_target_defaults_to_primary(0));
        assert!(!new_target_defaults_to_primary(1));
        assert!(!new_target_defaults_to_primary(2));
    }

    #[test]
    fn declared_child_pages_select_their_own_workspace() {
        assert_eq!(
            channel_admin_section_for_subpath(Some("targets")),
            ChannelAdminSection::Targets
        );
        assert_eq!(
            channel_admin_section_for_subpath(Some("apps")),
            ChannelAdminSection::Apps
        );
        assert_eq!(
            channel_admin_section_for_subpath(Some("targets/42")),
            ChannelAdminSection::Targets
        );
        assert_eq!(
            channel_admin_section_for_subpath(Some("channels")),
            ChannelAdminSection::Channels
        );
        assert_eq!(
            channel_admin_section_for_subpath(Some("unknown")),
            ChannelAdminSection::Channels
        );
        assert_eq!(
            channel_admin_section_for_subpath(None),
            ChannelAdminSection::Channels
        );
    }

    #[test]
    fn each_workspace_renders_exactly_its_own_card_sections() {
        // Landing renders everything; a focused workspace hides what it does not own.
        assert!(ChannelAdminSection::Channels.shows_targets());
        assert!(ChannelAdminSection::Channels.shows_modules());
        assert!(ChannelAdminSection::Channels.shows_oauth_apps());

        assert!(ChannelAdminSection::Targets.shows_targets());
        assert!(!ChannelAdminSection::Targets.shows_modules());
        assert!(!ChannelAdminSection::Targets.shows_oauth_apps());

        assert!(ChannelAdminSection::Apps.shows_oauth_apps());
        assert!(!ChannelAdminSection::Apps.shows_targets());
        assert!(!ChannelAdminSection::Apps.shows_modules());
    }

    fn bootstrap_with_channel(id: &str) -> ChannelAdminBootstrap {
        ChannelAdminBootstrap {
            channels: vec![ChannelDetail {
                translation_resource: None,
                display_name_source: Some(crate::model::ChannelNameDisplaySource::Translation {
                    locale: "en".into(),
                }),
                channel: ChannelRecord {
                    id: id.to_string(),
                    tenant_id: "tenant".to_string(),
                    slug: "default".to_string(),
                    name: "Default".to_string(),
                    is_active: true,
                    is_default: true,
                    settings: serde_json::json!({}),
                    created_at: "2026-01-01T00:00:00Z".to_string(),
                    updated_at: "2026-01-01T00:00:00Z".to_string(),
                },
                targets: vec![],
                module_bindings: vec![],
                oauth_apps: vec![],
            }],
            current_channel: None,
            channel_page: ChannelAdminPage {
                page: 1,
                per_page: 20,
                total: 1,
            },
            policy_sets: vec![],
            policy_page: ChannelAdminPage {
                page: 1,
                per_page: 20,
                total: 0,
            },
            channel_options: vec![],
            exact_names: Default::default(),
            legacy_names: Default::default(),
            available_modules: vec![],
            oauth_apps: vec![],
        }
    }

    #[test]
    fn bootstrap_selection_accepts_equivalent_uuid_spelling() {
        let id = uuid::Uuid::from_u128(0xabcdef);
        let uppercase = id.simple().to_string().to_uppercase();
        let scoped = admin_bootstrap_request(2, 3, Some(&uppercase), Some("invalid"));
        assert_eq!(scoped.channel_id, Some(id));
        assert_eq!(scoped.policy_set_id, None);
        assert!(selection_matches(&id.to_string(), &uppercase));
    }

    #[test]
    fn detects_existing_selection() {
        let bootstrap = bootstrap_with_channel("channel-a");
        assert!(channel_selection_exists(&bootstrap, "channel-a"));
        assert!(!channel_selection_exists(&bootstrap, "channel-b"));
    }

    #[test]
    fn normalizes_policy_set_and_rule_selection_cleanup() {
        let policy_sets = vec![ChannelResolutionPolicySetDetail {
            translation_resource: None,
            display_name_source: Some(crate::model::ChannelNameDisplaySource::Translation {
                locale: "en".into(),
            }),
            policy_set: ChannelResolutionPolicySetRecord {
                id: "set-a".to_string(),
                tenant_id: "tenant".to_string(),
                slug: "default".to_string(),
                name: "Default".to_string(),
                schema_version: 1,
                is_active: true,
                created_at: "2026-01-01T00:00:00Z".to_string(),
                updated_at: "2026-01-01T00:00:00Z".to_string(),
            },
            rules: vec![],
        }];

        assert_eq!(
            channel_policy_selection_cleanup(&policy_sets, Some("missing"), Some("rule-a")),
            ChannelPolicySelectionCleanup::ClearPolicySetAndRule
        );
        assert_eq!(
            channel_policy_selection_cleanup(&policy_sets, Some(" set-a "), Some("missing")),
            ChannelPolicySelectionCleanup::ClearRule
        );
        assert_eq!(
            channel_policy_selection_cleanup(&policy_sets, None, Some("rule-a")),
            ChannelPolicySelectionCleanup::ClearRule
        );
        assert_eq!(
            channel_policy_selection_cleanup(&policy_sets, Some("set-a"), None),
            ChannelPolicySelectionCleanup::None
        );
    }

    #[test]
    fn reorders_policy_rule_ids_and_rejects_invalid_moves() {
        let base = vec![
            "rule-1".to_string(),
            "rule-2".to_string(),
            "rule-3".to_string(),
        ];

        assert_eq!(
            reorder_policy_rule_ids(&base, 1, true),
            Some(vec![
                "rule-2".to_string(),
                "rule-1".to_string(),
                "rule-3".to_string(),
            ])
        );
        assert_eq!(
            reorder_policy_rule_ids(&base, 1, false),
            Some(vec![
                "rule-1".to_string(),
                "rule-3".to_string(),
                "rule-2".to_string(),
            ])
        );
        assert_eq!(reorder_policy_rule_ids(&base, 0, true), None);
        assert_eq!(reorder_policy_rule_ids(&base, 2, false), None);
    }

    #[test]
    fn policy_rule_form_state_builds_create_update_and_active_payloads() {
        let state = PolicyRuleFormState {
            priority: 20,
            is_active: true,
            action_channel_id: "channel-a".to_string(),
            host_equals: " shop.example.test ".to_string(),
            host_suffix: " ".to_string(),
            oauth_app_id: String::new(),
            surface: " http ".to_string(),
            locale: " ru-by ".to_string(),
        };

        let create = state.create_payload();
        assert_eq!(create.host_equals.as_deref(), Some("shop.example.test"));
        assert_eq!(create.host_suffix, None);
        assert_eq!(create.surface.as_deref(), Some("http"));
        assert_eq!(create.locale.as_deref(), Some("ru-by"));

        assert_eq!(state.update_payload(&state), None);
        let changed_host = PolicyRuleFormState {
            host_equals: "other.example.test".into(),
            ..state.clone()
        };
        assert_eq!(
            changed_host.update_payload(&state),
            Some(UpdateResolutionRulePayload {
                host_equals: Some(PolicyRuleFieldEdit::new(
                    "shop.example.test".into(),
                    "other.example.test".into()
                )),
                ..Default::default()
            })
        );
        let mut edited = state.clone();
        edited.priority = 50;
        edited.host_equals = "new.example.test ".into();
        edited.locale = " ".into();
        edited.surface = "http".into();
        let update = edited.update_payload(&state).unwrap();
        assert_eq!(
            update,
            UpdateResolutionRulePayload {
                priority: Some(PolicyRuleFieldEdit::new(20, 50)),
                host_equals: Some(PolicyRuleFieldEdit::new(
                    "shop.example.test".into(),
                    "new.example.test".into()
                )),
                locale: Some(PolicyRuleFieldEdit::new(" ru-by ".into(), String::new())),
                ..Default::default()
            }
        );
        edited = state.clone();
        edited.host_equals = "shop.example.test".into();
        assert_eq!(edited.update_payload(&state), None);

        let active = policy_rule_active_update_payload(false);
        assert_eq!(
            active.is_active,
            Some(PolicyRuleFieldEdit::new(true, false))
        );
        assert_eq!(active.priority, None);
    }

    #[test]
    fn policy_rule_locale_repair_keeps_the_exact_invalid_observation() {
        let before = PolicyRuleFormState {
            priority: 10,
            is_active: false,
            action_channel_id: "channel-a".into(),
            host_equals: String::new(),
            host_suffix: String::new(),
            oauth_app_id: String::new(),
            surface: String::new(),
            locale: " UND ".into(),
        };
        assert!(before.update_payload(&before).is_none());
        let repaired = PolicyRuleFormState {
            locale: " en ".into(),
            ..before.clone()
        };
        assert_eq!(
            repaired.update_payload(&before),
            Some(UpdateResolutionRulePayload {
                locale: Some(PolicyRuleFieldEdit::new(" UND ".into(), "en".into())),
                ..Default::default()
            })
        );
    }

    #[test]
    fn channel_lifecycle_toggle_derives_the_owner_command_and_operator_copy() {
        let deactivate = channel_lifecycle_toggle(true);
        assert!(!deactivate.next_is_active);
        assert_eq!(deactivate.label_key, "channel.card.deactivate");
        assert_eq!(deactivate.feedback_key, "channel.feedback.deactivated");

        let activate = channel_lifecycle_toggle(false);
        assert!(activate.next_is_active);
        assert_eq!(activate.label_key, "channel.card.activate");
        assert_eq!(activate.feedback_key, "channel.feedback.activated");
    }

    #[test]
    fn channel_status_badge_is_derived_from_is_active() {
        let active = channel_status_badge(true);
        assert_eq!(active.label_key, "channel.card.statusActive");
        assert_eq!(active.label_fallback, "Active");

        let inactive = channel_status_badge(false);
        assert_eq!(inactive.label_key, "channel.card.statusInactive");
        assert_eq!(inactive.label_fallback, "Inactive");
    }

    #[test]
    fn missing_name_notice_depends_on_exact_storage_and_actual_display_source() {
        use crate::model::ChannelNameDisplaySource;
        let english = ChannelNameDisplaySource::Translation {
            locale: "en".into(),
        };
        let french = ChannelNameDisplaySource::Translation {
            locale: "fr".into(),
        };
        assert_eq!(
            missing_name_display("fr", false, Some(&english)),
            Some(MissingNameDisplay::Translation("en"))
        );
        assert_eq!(
            missing_name_display("fr", false, Some(&ChannelNameDisplaySource::Slug)),
            Some(MissingNameDisplay::Slug)
        );
        assert_eq!(
            missing_name_display("fr", false, None),
            Some(MissingNameDisplay::Unspecified)
        );
        assert_eq!(missing_name_display("fr", true, Some(&french)), None);
        assert_eq!(missing_name_display("fr", false, Some(&french)), None);
    }

    #[test]
    fn translation_shortcut_does_not_treat_a_slug_as_a_source() {
        use crate::model::ChannelNameDisplaySource;
        let resource =
            rustok_ui_core::translation_workflow_route::TranslationWorkflowSeed::from_query(
                Some("channel"),
                Some("control_plane_copy"),
                Some("1:550e8400-e29b-41d4-a716-446655440000"),
            )
            .unwrap();
        let english = ChannelNameDisplaySource::Translation {
            locale: "en".into(),
        };
        assert_eq!(
            missing_name_translation_target("fr", false, Some(&english), Some(&resource)),
            Some(resource.clone())
        );
        assert!(
            missing_name_translation_target(
                "fr",
                false,
                Some(&ChannelNameDisplaySource::Slug),
                Some(&resource)
            )
            .is_none()
        );
        assert!(
            missing_name_translation_target("en", true, Some(&english), Some(&resource)).is_none()
        );
    }

    #[test]
    fn command_observation_changes_on_refresh_or_selection() {
        let stamp = CatalogStamp {
            generation: 1,
            tenant: Some("site".into()),
            refresh: 0,
            request: admin_bootstrap_request(1, 1, None, None),
        };
        let refreshed = CatalogStamp {
            refresh: 1,
            ..stamp.clone()
        };
        let other_page = CatalogStamp {
            request: admin_bootstrap_request(2, 1, None, None),
            ..stamp.clone()
        };
        assert_ne!(stamp, refreshed);
        assert_ne!(stamp, other_page);
        assert!(stamp.same_scope(Some(1), Some("site")));
        assert!(!stamp.same_scope(Some(2), Some("site")));
        assert!(!stamp.same_scope(Some(1), Some("other")));
        assert!(!stamp.same_scope(None, Some("site")));
    }

    #[test]
    fn retained_catalog_never_crosses_auth_generation_or_tenant() {
        assert!(catalog_scope_matches(
            Some(1),
            Some("one"),
            Some(1),
            Some("one")
        ));
        assert!(!catalog_scope_matches(
            Some(1),
            Some("one"),
            Some(2),
            Some("one")
        ));
        assert!(!catalog_scope_matches(
            Some(1),
            Some("one"),
            Some(1),
            Some("two")
        ));
        assert!(!catalog_scope_matches(
            Some(1),
            Some("one"),
            None,
            Some("one")
        ));
        assert!(!catalog_scope_matches(None, None, None, None));
        assert!(catalog_scope_matches(Some(1), None, Some(1), None));
    }

    #[test]
    fn name_draft_does_not_follow_an_auth_transition_in_the_same_tenant() {
        let original = CreateNameScope {
            auth_generation: 1,
            tenant: Some("site".into()),
            locale: "en".into(),
        };
        let changed = CreateNameScope {
            auth_generation: 2,
            ..original.clone()
        };
        let mut draft = CreateNameDraft::default();
        draft.observe("Name", Some(original.clone()));
        draft.observe("Edited", Some(changed.clone()));
        assert_eq!(draft.bound(), Some(&original));
        assert_ne!(draft.bound(), Some(&changed));
        draft.observe("", Some(changed.clone()));
        draft.observe("New name", Some(changed.clone()));
        assert_eq!(draft.bound(), Some(&changed));
    }

    #[test]
    fn new_name_draft_does_not_change_language_or_tenant_until_cleared() {
        let french = CreateNameScope {
            auth_generation: 1,
            tenant: Some("first".into()),
            locale: "fr".into(),
        };
        let english = CreateNameScope {
            auth_generation: 2,
            tenant: Some("second".into()),
            locale: "en".into(),
        };
        let mut draft = CreateNameDraft::default();
        draft.observe("Boutique", Some(french.clone()));
        draft.observe("Boutique corrigée", Some(english.clone()));
        assert_eq!(draft.bound(), Some(&french));
        draft.observe(" ", Some(english.clone()));
        draft.observe("Shop", Some(english.clone()));
        assert_eq!(draft.bound(), Some(&english));

        let mut unknown = CreateNameDraft::default();
        unknown.observe("Shop", None);
        unknown.observe("Shop again", Some(english));
        assert!(unknown.bound().is_none());
    }

    fn test_name_edit() -> crate::model::ChannelNameEdit {
        crate::model::ChannelNameEdit {
            locale: "fr".into(),
            revision: Some("12".into()),
        }
    }

    #[test]
    fn channel_rename_command_trims_the_name_into_the_owner_payload() {
        let command = channel_rename_command("  Shop site  ", test_name_edit())
            .expect("a non-empty name is valid");
        assert_eq!(command.payload.name.as_deref(), Some("Shop site"));
        assert_eq!(command.payload.name_edit, Some(test_name_edit()));
        assert!(
            command.payload.settings.is_none(),
            "rename must not rewrite settings"
        );
        assert_eq!(command.feedback_key, "channel.feedback.renamed");
        assert_eq!(command.feedback_fallback, "Channel `{slug}` was renamed.");
    }

    #[test]
    fn channel_rename_command_rejects_a_blank_name_with_the_form_message() {
        for blank in ["", "   ", "\t\n"] {
            let error = channel_rename_command(blank, test_name_edit())
                .expect_err("a blank name must not be sent");
            assert_eq!(error.key, "channel.error.nameRequired");
            assert_eq!(error.fallback, "Channel name must not be empty");
        }
    }

    #[test]
    fn channel_delete_feedback_matches_the_catalog_key() {
        assert_eq!(
            CHANNEL_DELETE_FEEDBACK.feedback_key,
            "channel.feedback.deleted"
        );
        assert_eq!(
            CHANNEL_DELETE_FEEDBACK.feedback_fallback,
            "Channel `{slug}` was deleted."
        );
    }

    #[test]
    fn policy_rule_create_form_state_initializes_with_next_priority_and_default_channel() {
        let channels = vec![ChannelAdminOption {
            id: "channel_01".to_string(),
            slug: "web".to_string(),
            name: "Web".to_string(),
        }];

        let empty_rules = Vec::new();
        let state_empty = policy_rule_create_form_state(&empty_rules, &channels);
        assert_eq!(state_empty.priority, 10);
        assert!(state_empty.is_active);
        assert_eq!(state_empty.action_channel_id, "channel_01");
        assert_eq!(state_empty.surface, "http");

        let existing_rules = vec![ChannelResolutionRuleRecord {
            id: "rule_01".to_string(),
            policy_set_id: "policy_set_01".to_string(),
            priority: 25,
            is_active: true,
            action_channel_id: "channel_01".to_string(),
            definition: ChannelResolutionRuleDefinitionRecord {
                predicates: vec![],
                action: ChannelResolutionActionRecord::ResolveToChannel {
                    channel_id: "channel_01".to_string(),
                },
            },
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        }];
        let state_with_rules = policy_rule_create_form_state(&existing_rules, &channels);
        assert_eq!(state_with_rules.priority, 35);
    }

    #[test]
    fn policy_rule_edit_form_state_prefills_predicates_and_action_channel() {
        let rule = ChannelResolutionRuleRecord {
            id: "rule_01".to_string(),
            policy_set_id: "policy_set_01".to_string(),
            priority: 30,
            is_active: false,
            action_channel_id: "channel_01".to_string(),
            definition: ChannelResolutionRuleDefinitionRecord {
                predicates: vec![
                    ChannelResolutionPredicateRecord::HostEquals("shop.example.test".to_string()),
                    ChannelResolutionPredicateRecord::OAuthAppEquals(
                        "550e8400-e29b-41d4-a716-446655440000".to_string(),
                    ),
                    ChannelResolutionPredicateRecord::SurfaceIs("http".to_string()),
                    ChannelResolutionPredicateRecord::LocaleEquals("ru-by".to_string()),
                ],
                action: ChannelResolutionActionRecord::ResolveToChannel {
                    channel_id: "channel_01".to_string(),
                },
            },
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        };
        let form_state = policy_rule_edit_form_state(&rule);

        assert_eq!(form_state.priority, 30);
        assert!(!form_state.is_active);
        assert_eq!(form_state.action_channel_id, "channel_01");
        assert_eq!(form_state.host_equals, "shop.example.test");
        assert_eq!(
            form_state.oauth_app_id,
            "550e8400-e29b-41d4-a716-446655440000"
        );
        assert_eq!(form_state.surface, "http");
        assert_eq!(form_state.locale, "ru-by");
    }
}
