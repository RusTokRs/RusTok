use super::artifact_admission_panel::ArtifactAdmissionPanel;
use super::artifact_inventory_panel::ArtifactInventoryPanel;
use super::composition_dependency_dialog::{
    CompositionChange, CompositionDependencyDialog, PendingCompositionChange,
};
use super::detail::json_editor::parse_scalar_input_value;
use super::module_card::ModuleCard;
use super::module_detail_panel::{ModuleDetailPanel, ModuleDetailPanelInput};
use super::module_update_card::ModuleUpdateCard;
use super::observation::{
    build_empty_message, lifecycle_observations_current, remember_lifecycle_receipt,
};
use super::transition_control_card::{
    TransitionAction, TransitionControlCard, transition_action_available,
};
use crate::app::providers::enabled_modules::use_enabled_modules_context;
use crate::entities::module::{
    BuildJob, InstalledModule, MarketplaceModule, ModuleCompositionSnapshot, ModuleInfo,
    ModuleOperationRecoveryPlan, ModuleSettingField, TenantModule,
};
use crate::features::modules::transport;
#[cfg(target_arch = "wasm32")]
use crate::features::modules::transport::build_progress_socket::{
    BuildProgressSocket, SocketMaintenance, build_poll_due,
};
use crate::shared::ui::ui_success_message as UiSuccessMessage;
use crate::use_admin_locale;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::{use_navigate, use_query_map};
#[cfg(target_arch = "wasm32")]
use leptos_use::use_interval_fn;
use rustok_api::{MarketplaceRegistryFreshness, MarketplaceRegistryStatus};
use rustok_api::{ModuleRetentionHoldView, ModuleTransitionCheckpointView};
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_ui_forms::FormState;
use rustok_ui_leptos::{Icon, IconName};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ModulesTab {
    Installed,
    Marketplace,
    Updates,
}

#[derive(Clone, PartialEq, Eq)]
struct CatalogFilters {
    search: String,
    category: String,
    tag: String,
    source: String,
    trust_level: String,
    only_compatible: bool,
    installed_only: bool,
}

impl Default for CatalogFilters {
    fn default() -> Self {
        Self {
            search: String::new(),
            category: "all".to_string(),
            tag: "all".to_string(),
            source: "all".to_string(),
            trust_level: "all".to_string(),
            only_compatible: false,
            installed_only: false,
        }
    }
}

fn humanize_label(value: &str) -> String {
    value
        .to_lowercase()
        .split('_')
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn registry_status_label(status: MarketplaceRegistryStatus) -> &'static str {
    match status {
        MarketplaceRegistryStatus::Unknown => "Unknown",
        MarketplaceRegistryStatus::Ready => "Ready",
        MarketplaceRegistryStatus::Degraded => "Degraded",
    }
}

fn registry_status_class(status: MarketplaceRegistryStatus) -> &'static str {
    match status {
        MarketplaceRegistryStatus::Ready => {
            "bg-emerald-100 text-emerald-800 dark:bg-emerald-950 dark:text-emerald-200"
        }
        MarketplaceRegistryStatus::Unknown => "bg-secondary text-secondary-foreground",
        MarketplaceRegistryStatus::Degraded => "bg-destructive/10 text-destructive",
    }
}

fn format_registry_last_success(unix_ms: Option<u64>) -> String {
    unix_ms
        .and_then(|value| i64::try_from(value).ok())
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|value| value.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_else(|| "Never".to_string())
}

fn pretty_json(value: &str) -> String {
    rustok_settings::parse_settings_json(value)
        .ok()
        .and_then(|json| serde_json::to_string_pretty(&json).ok())
        .unwrap_or_else(|| value.to_string())
}

fn parse_settings_object(
    value: &str,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    match rustok_settings::parse_settings_json(value) {
        Ok(serde_json::Value::Object(object)) => Ok(object),
        _ => Err("The stored module settings snapshot is not a valid JSON object. Refresh or repair it before editing.".to_string()),
    }
}

fn schema_supports_generated_form(schema: &[ModuleSettingField]) -> bool {
    !schema.is_empty()
}

fn setting_field_draft_value(
    field: &ModuleSettingField,
    value: Option<&serde_json::Value>,
) -> String {
    let value = value.or(field.default_value.as_ref());
    match field.value_type.as_str() {
        "string" => value
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string(),
        "integer" | "number" => value
            .and_then(serde_json::Value::as_number)
            .map(ToString::to_string)
            .unwrap_or_default(),
        "boolean" => value
            .and_then(serde_json::Value::as_bool)
            .map(|flag| flag.to_string())
            .unwrap_or_else(|| "false".to_string()),
        "object" | "array" | "json" | "any" => value
            .and_then(|value| serde_json::to_string_pretty(value).ok())
            .unwrap_or_default(),
        _ => value.map(ToString::to_string).unwrap_or_default(),
    }
}

fn visible_settings_schema(
    schema: &[ModuleSettingField],
    enabled: &HashSet<String>,
) -> Vec<ModuleSettingField> {
    schema
        .iter()
        .filter(|field| {
            field
                .required_modules
                .iter()
                .all(|slug| enabled.contains(slug))
        })
        .cloned()
        .collect()
}

fn settings_snapshot_object(
    tenant_module: Option<&TenantModule>,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    tenant_module
        .map(|module| parse_settings_object(&module.settings))
        .transpose()
        .map(|object| object.unwrap_or_default())
}

fn validate_settings_snapshot(
    schema: &[ModuleSettingField],
    tenant_module: Option<&TenantModule>,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let object = settings_snapshot_object(tenant_module)?;
    for field in schema {
        let Some(value) = object.get(&field.key) else {
            continue;
        };
        let representable = rustok_settings::setting_value_matches_type(&field.value_type, value);
        if !representable || (!field.options.is_empty() && !field.options.contains(value)) {
            return Err(format!(
                "Stored setting '{}' cannot be represented by its current form",
                field.key
            ));
        }
    }
    Ok(object)
}

fn build_settings_form_draft(
    schema: &[ModuleSettingField],
    tenant_module: Option<&TenantModule>,
) -> Result<HashMap<String, String>, String> {
    let existing = settings_snapshot_object(tenant_module)?;

    Ok(schema
        .iter()
        .map(|field| {
            (
                field.key.clone(),
                setting_field_draft_value(field, existing.get(&field.key)),
            )
        })
        .collect())
}

type SettingsDraftScope = (String, Option<TenantModule>, Vec<ModuleSettingField>);

#[derive(Clone, Debug, PartialEq)]
struct StoredSettingsDraft {
    scope: SettingsDraftScope,
    raw: String,
    fields: HashMap<String, String>,
}

// Save only dirty drafts, and restore them with the original snapshot/schema.
// A restored stale scope is rejected by the normal conflict check.
fn switch_cached_settings_draft(
    drafts: &mut HashMap<String, StoredSettingsDraft>,
    outgoing: Option<StoredSettingsDraft>,
    next_slug: Option<&str>,
) -> Option<StoredSettingsDraft> {
    if let Some(draft) = outgoing {
        drafts.insert(draft.scope.0.clone(), draft);
    }
    next_slug.and_then(|slug| drafts.remove(slug))
}

fn clear_submitted_cached_draft(
    drafts: &mut HashMap<String, StoredSettingsDraft>,
    submitted: &StoredSettingsDraft,
) {
    let slug = &submitted.scope.0;
    if drafts.get(slug) == Some(submitted) {
        drafts.remove(slug);
    }
}

// Ignore unrelated reactive updates and retain a dirty draft if the same
// module's owner snapshot or schema changes; the operator must discard it.
fn should_reset_settings_draft(
    previous: Option<&SettingsDraftScope>,
    next: Option<&SettingsDraftScope>,
    dirty: bool,
) -> bool {
    if previous == next {
        return false;
    }
    !dirty || !matches!((previous, next), (Some(old), Some(new)) if old.0 == new.0)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum RecoveryCommandKind {
    Retry,
    Compensate,
}

type RecoveryCommands = HashMap<(String, RecoveryCommandKind), (i64, String)>;

fn retained_recovery_command(
    commands: &mut RecoveryCommands,
    identity: (String, RecoveryCommandKind),
    revision: i64,
) -> (i64, String) {
    commands
        .entry(identity)
        .or_insert_with(|| (revision, uuid::Uuid::new_v4().to_string()))
        .clone()
}

fn merge_selected_transition(
    active: &mut Vec<ModuleTransitionCheckpointView>,
    selected: ModuleTransitionCheckpointView,
) {
    let newer = active
        .iter()
        .find(|item| {
            item.operation_id == selected.operation_id && item.revision >= selected.revision
        })
        .cloned();
    active.retain(|item| item.operation_id != selected.operation_id);
    active.insert(0, newer.unwrap_or(selected));
}

fn retained_command_key<K: Eq + std::hash::Hash>(
    keys: &mut HashMap<K, String>,
    identity: K,
) -> String {
    keys.entry(identity)
        .or_insert_with(|| uuid::Uuid::new_v4().to_string())
        .clone()
}

fn transition_command_identity(
    operation_id: String,
    observed_revision: i64,
    action: TransitionAction,
) -> (String, TransitionAction, i64) {
    (operation_id, action, observed_revision)
}

fn admits_workspace_mutation(scope_current: bool, writing: bool, reconciling: bool) -> bool {
    scope_current && !writing && !reconciling
}

fn accepts_module_refresh_response(
    requested_sequence: u64,
    current_sequence: Option<u64>,
    scope_current: bool,
) -> bool {
    scope_current && current_sequence == Some(requested_sequence)
}

fn accepts_module_detail_response(
    requested_slug: &str,
    selected_slug: Option<&str>,
    requested_sequence: u64,
    current_sequence: u64,
    scope_ready: bool,
    expected_scope_generation: u64,
    current_scope_generation: u64,
) -> bool {
    accepts_module_refresh_response(
        requested_sequence,
        Some(current_sequence),
        scope_ready && expected_scope_generation == current_scope_generation,
    ) && selected_slug == Some(requested_slug)
}

fn tenant_projections_current(
    registry: &[ModuleInfo],
    tenant_modules: &[TenantModule],
    installed: Option<&[InstalledModule]>,
    acknowledged: &HashMap<String, i64>,
) -> bool {
    let installed_slugs = installed.map(|rows| rows.iter().map(|row| row.slug.as_str()).collect());
    lifecycle_observations_current(
        registry
            .iter()
            .map(|row| (row.module_slug.as_str(), row.lifecycle_revision)),
        tenant_modules
            .iter()
            .map(|row| (row.module_slug.as_str(), row.revision)),
        installed_slugs.as_ref(),
        acknowledged,
    )
}

fn settings_expected_revision(
    tenant_module: Option<&TenantModule>,
    registry_revision: Option<i64>,
) -> Option<i64> {
    tenant_module
        .map(|module| module.revision)
        .or_else(|| registry_revision.filter(|revision| *revision == 0))
}

fn schema_settings_payload(
    schema: &[ModuleSettingField],
    draft: &HashMap<String, String>,
    initial_draft: &HashMap<String, String>,
    mut payload: serde_json::Map<String, serde_json::Value>,
) -> Result<String, String> {
    for field in schema {
        let raw = draft.get(&field.key).cloned().unwrap_or_default();
        if initial_draft
            .get(&field.key)
            .is_some_and(|initial| initial == &raw)
        {
            continue;
        }
        let trimmed = raw.trim();

        let value = match field.value_type.as_str() {
            "string" => serde_json::Value::String(raw),
            "integer" => {
                if trimmed.is_empty() {
                    payload.remove(&field.key);
                    continue;
                }
                parse_scalar_input_value(trimmed, "integer")
                    .ok_or_else(|| format!("{} must be an integer", humanize_label(&field.key)))?
            }
            "number" => {
                if trimmed.is_empty() {
                    payload.remove(&field.key);
                    continue;
                }
                parse_scalar_input_value(trimmed, "number").ok_or_else(|| {
                    format!(
                        "{} must be a finite JSON number",
                        humanize_label(&field.key)
                    )
                })?
            }
            "boolean" => serde_json::Value::Bool(trimmed.eq_ignore_ascii_case("true")),
            "object" => {
                if trimmed.is_empty() {
                    payload.remove(&field.key);
                    continue;
                }
                let parsed = rustok_settings::parse_settings_json(trimmed).map_err(|err| {
                    format!("{} must be valid JSON: {}", humanize_label(&field.key), err)
                })?;
                if !parsed.is_object() {
                    return Err(format!(
                        "{} must be a JSON object",
                        humanize_label(&field.key)
                    ));
                }
                parsed
            }
            "array" => {
                if trimmed.is_empty() {
                    payload.remove(&field.key);
                    continue;
                }
                let parsed = rustok_settings::parse_settings_json(trimmed).map_err(|err| {
                    format!("{} must be valid JSON: {}", humanize_label(&field.key), err)
                })?;
                if !parsed.is_array() {
                    return Err(format!(
                        "{} must be a JSON array",
                        humanize_label(&field.key)
                    ));
                }
                parsed
            }
            "json" | "any" => {
                if trimmed.is_empty() {
                    payload.remove(&field.key);
                    continue;
                }
                rustok_settings::parse_settings_json(trimmed).map_err(|err| {
                    format!("{} must be valid JSON: {}", humanize_label(&field.key), err)
                })?
            }
            _ => continue,
        };

        payload.insert(field.key.clone(), value);
    }

    serde_json::to_string(&serde_json::Value::Object(payload))
        .map_err(|err| format!("Failed to serialize module settings: {err}"))
}

fn tab_button_class(active: bool) -> &'static str {
    if active {
        "inline-flex items-center justify-center rounded-md bg-background px-3 py-2 text-sm font-medium text-foreground shadow-sm transition-colors"
    } else {
        "inline-flex items-center justify-center rounded-md px-3 py-2 text-sm font-medium text-muted-foreground transition-colors hover:text-foreground"
    }
}

fn catalog_entry_to_module_info(module: &MarketplaceModule) -> ModuleInfo {
    ModuleInfo {
        module_slug: module.slug.clone(),
        name: module.name.clone(),
        description: module.description.clone(),
        version: module.latest_version.clone(),
        kind: module.kind.clone(),
        dependencies: module.dependencies.clone(),
        enabled: false,
        lifecycle_revision: 0,
        ownership: module.ownership.clone(),
        trust_level: module.trust_level.clone(),
        has_admin_ui: module.has_admin_ui,
        has_storefront_ui: module.has_storefront_ui,
        ui_classification: module.ui_classification.clone(),
        recommended_admin_surfaces: module.recommended_admin_surfaces.clone(),
        showcase_admin_surfaces: module.showcase_admin_surfaces.clone(),
    }
}

fn is_candidate_build(build: &BuildJob) -> bool {
    build.manifest_ref.starts_with("platform_candidate:")
}

fn is_build_active(build: &BuildJob) -> bool {
    matches!(
        build.status,
        rustok_api::PlatformBuildStatus::Queued | rustok_api::PlatformBuildStatus::Running
    )
}

fn recovery_plan_action_label(plan: &ModuleOperationRecoveryPlan) -> &'static str {
    match plan.recommended_action.as_str() {
        "retry_post_hook" => "Retry post-hook",
        "compensating_toggle" | "compensate" => "Compensate",
        _ if plan.retryable => "Retry available",
        _ => "Manual review",
    }
}

fn recovery_plan_summary(plan: &ModuleOperationRecoveryPlan) -> String {
    let issue = humanize_label(&plan.issue);
    let action = recovery_plan_action_label(plan);
    match plan
        .error_message
        .as_ref()
        .filter(|message| !message.is_empty())
    {
        Some(error) => format!("{issue}: {error} ({action})"),
        None => format!("{issue} ({action})"),
    }
}

fn normalize_catalog_filters(filters: &CatalogFilters) -> transport::MarketplaceVariables {
    transport::MarketplaceVariables {
        search: (!filters.search.trim().is_empty()).then(|| filters.search.trim().to_string()),
        category: (filters.category != "all").then(|| filters.category.clone()),
        tag: (filters.tag != "all").then(|| filters.tag.clone()),
        source: (filters.source != "all").then(|| filters.source.clone()),
        trust_level: (filters.trust_level != "all").then(|| filters.trust_level.clone()),
        only_compatible: filters.only_compatible.then_some(true),
        installed_only: filters.installed_only.then_some(true),
    }
}

#[component]
pub fn ModulesList(
    admin_surface: String,
    modules: Vec<ModuleInfo>,
    marketplace_modules: Vec<MarketplaceModule>,
    marketplace_registry_freshness: Vec<MarketplaceRegistryFreshness>,
    composition_snapshot: Option<ModuleCompositionSnapshot>,
    installed_modules: Vec<InstalledModule>,
    installed_modules_known: bool,
    tenant_modules: Vec<TenantModule>,
    active_build: Option<BuildJob>,
    active_build_known: bool,
    build_history: Option<Vec<BuildJob>>,
    recovery_plans: Option<Vec<ModuleOperationRecoveryPlan>>,
) -> impl IntoView {
    let i18n = use_admin_locale();
    let initial_projections_current = tenant_projections_current(
        &modules,
        &tenant_modules,
        installed_modules_known.then_some(installed_modules.as_slice()),
        &HashMap::new(),
    );
    let (module_list, set_module_list) = signal(modules);
    let (marketplace_catalog, set_marketplace_catalog) = signal(marketplace_modules);
    let (registry_freshness, set_registry_freshness) = signal(marketplace_registry_freshness);
    let (composition_revision, set_composition_revision) =
        signal(composition_snapshot.map(|snapshot| snapshot.revision));
    let (installed_module_list, set_installed_module_list) = signal(installed_modules);
    let (tenant_module_list, set_tenant_module_list) = signal(tenant_modules);
    let (active_build_state, set_active_build_state) = signal(active_build);
    let active_build_confirmed = RwSignal::new(active_build_known);
    let installed_composition_confirmed = RwSignal::new(installed_modules_known);
    let registry_confirmed = RwSignal::new(initial_projections_current);
    let tenant_reconciliation_required = RwSignal::new(!initial_projections_current);
    let tenant_reconciliation_error = RwSignal::new((!initial_projections_current).then(|| {
        "Registry and tenant settings have not reached the same revision. Writes remain blocked.".to_string()
    }));
    let acknowledged_lifecycle_revisions = RwSignal::new(HashMap::<String, i64>::new());
    let (build_history_state, set_build_history_state) = signal(build_history);
    let (selected_module_slug, set_selected_module_slug) = signal::<Option<String>>(None);
    let (selected_module_detail, set_selected_module_detail) =
        signal::<Option<MarketplaceModule>>(None);
    let (module_detail_loading, set_module_detail_loading) = signal(false);
    let (module_detail_request, set_module_detail_request) = signal(0_u64);
    let (catalog_filter_draft, set_catalog_filter_draft) = signal(CatalogFilters::default());
    let (applied_catalog_filters, set_applied_catalog_filters) = signal(CatalogFilters::default());
    let (catalog_refreshing, set_catalog_refreshing) = signal(false);
    let (known_categories, set_known_categories) = signal(
        marketplace_catalog
            .get_untracked()
            .into_iter()
            .map(|module| module.category)
            .filter(|category| !category.is_empty())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>(),
    );
    let (known_tags, set_known_tags) = signal(
        marketplace_catalog
            .get_untracked()
            .into_iter()
            .flat_map(|module| module.tags)
            .filter(|tag| !tag.is_empty())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>(),
    );
    let (known_sources, set_known_sources) = signal(
        marketplace_catalog
            .get_untracked()
            .into_iter()
            .map(|module| module.source)
            .filter(|source| !source.is_empty())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>(),
    );
    let (selected_tab, set_selected_tab) = signal(ModulesTab::Installed);
    let (loading_slug, set_loading_slug) = signal::<Option<String>>(None);
    let (platform_loading_slug, set_platform_loading_slug) = signal::<Option<String>>(None);
    let (settings_loading_slug, set_settings_loading_slug) = signal::<Option<String>>(None);
    let (module_settings_draft, set_module_settings_draft) = signal("{}".to_string());
    let (module_settings_form_draft, set_module_settings_form_draft) =
        signal(HashMap::<String, String>::new());
    let (settings_draft_scope, set_settings_draft_scope) =
        signal::<Option<SettingsDraftScope>>(None);
    let (settings_draft_dirty, set_settings_draft_dirty) = signal(false);
    // Component-local only: never persist drafts across auth scopes or reloads.
    let (settings_draft_cache, set_settings_draft_cache) =
        signal(HashMap::<String, StoredSettingsDraft>::new());
    let (form_state, set_form_state) = signal(FormState::idle());
    let (success_message, set_success_message) = signal::<Option<String>>(None);
    let recovery_confirmed = RwSignal::new(recovery_plans.is_some());
    let (failed_recovery_plans, set_failed_recovery_plans) =
        signal(recovery_plans.unwrap_or_default());
    let (recovery_refreshing, set_recovery_refreshing) = signal(false);
    let (recovery_action_operation_id, set_recovery_action_operation_id) =
        signal::<Option<String>>(None);
    let token = use_token();
    let tenant = use_tenant();
    let auth = use_auth();
    let initial_scope_generation = auth.client_scope().generation;
    let auth_for_edit = auth.clone();
    let auth_for_save = auth.clone();
    let auth_for_reload = auth.clone();
    let auth_for_detail = auth.clone();
    let auth_for_refresh = auth.clone();
    let refresh_scope = Signal::derive(move || auth_for_refresh.client_scope());
    let refresh_scope_current =
        move |token_value: &Option<String>, tenant_value: &Option<String>| {
            refresh_scope.try_get_untracked().is_some_and(|scope| {
                scope.is_ready() && scope.generation == initial_scope_generation
            }) && token_value
                .as_deref()
                .is_some_and(|value| !value.is_empty())
                && tenant_value
                    .as_deref()
                    .is_some_and(|value| !value.is_empty())
                && token.try_get_untracked().as_ref() == Some(token_value)
                && tenant.try_get_untracked().as_ref() == Some(tenant_value)
        };
    let navigate = use_navigate();
    let query = use_query_map();
    let enabled_modules = StoredValue::new(use_enabled_modules_context());
    let is_showcase_surface = admin_surface == "next-admin";

    let (active_transitions, set_active_transitions) =
        signal::<Vec<ModuleTransitionCheckpointView>>(Vec::new());
    let (transition_error, set_transition_error) = signal::<Option<String>>(None);
    let transition_command_busy = RwSignal::new(false);
    let transition_read_pending = RwSignal::new(false);
    let transition_action_error = RwSignal::new(None::<String>);
    let transition_keys = RwSignal::new(HashMap::<(String, TransitionAction, i64), String>::new());
    let selected_transition = Signal::derive(move || {
        let values = query.get();
        values.get("op_id").or_else(|| values.get("operation_id"))
    });
    let (transition_request, set_transition_request) = signal(0_u64);
    let (transition_scope, set_transition_scope) =
        signal::<Option<(Option<String>, Option<String>, Option<String>)>>(None);
    let (retention_holds, set_retention_holds) = signal::<Vec<ModuleRetentionHoldView>>(vec![]);
    let (retention_error, set_retention_error) = signal::<Option<String>>(None);
    let (retention_scope, set_retention_scope) =
        signal::<Option<(Option<String>, Option<String>, Option<String>)>>(None);

    let refresh_transition_state = move || {
        let token_val = token.get_untracked();
        let tenant_val = tenant.get_untracked();
        let op_id_opt = selected_transition.get_untracked();
        if !refresh_scope_current(&token_val, &tenant_val)
            || transition_command_busy.try_get_untracked() != Some(false)
        {
            return;
        }
        let Some(request) = transition_request
            .try_get_untracked()
            .and_then(|value| value.checked_add(1))
        else {
            return;
        };
        set_transition_request.set(request);
        transition_read_pending.set(true);
        let scope = (token_val.clone(), tenant_val.clone(), op_id_opt.clone());

        spawn_local(async move {
            let current = || {
                accepts_module_refresh_response(
                    request,
                    transition_request.try_get_untracked(),
                    refresh_scope_current(&token_val, &tenant_val),
                ) && selected_transition.try_get_untracked().as_ref() == Some(&op_id_opt)
            };
            if !current() {
                return;
            }
            let mut selection_error = None;
            let selected = if let Some(op_id) = op_id_opt.clone() {
                match transport::fetch_transition_checkpoint(
                    token_val.clone(),
                    tenant_val.clone(),
                    op_id.clone(),
                )
                .await
                {
                    Ok(Some(checkpoint)) if checkpoint.operation_id == op_id => Some(checkpoint),
                    Ok(_) => {
                        selection_error = Some(
                            "The selected transition was not found or did not match.".to_string(),
                        );
                        None
                    }
                    Err(error) => {
                        selection_error =
                            Some(format!("Failed to load selected transition: {error}"));
                        None
                    }
                }
            } else {
                None
            };
            if !current() {
                return;
            }
            let active_result =
                transport::fetch_active_transitions(token_val.clone(), tenant_val.clone()).await;
            if !current() {
                return;
            }
            match active_result {
                Ok(mut active) => {
                    if let Some(checkpoint) = selected {
                        merge_selected_transition(&mut active, checkpoint);
                    }
                    if active_transitions.get_untracked() != active {
                        set_active_transitions.set(active);
                    }
                    if transition_error.get_untracked() != selection_error {
                        set_transition_error.set(selection_error);
                    }
                }
                Err(error) => {
                    set_active_transitions.set(Vec::new());
                    set_transition_error
                        .set(Some(format!("Failed to load module transitions: {error}")));
                }
            }
            if transition_scope.get_untracked().as_ref() != Some(&scope) {
                set_transition_scope.set(Some(scope.clone()));
            }

            let holds_result =
                transport::fetch_retention_holds(token_val.clone(), tenant_val.clone()).await;
            if !current() {
                return;
            }
            match holds_result {
                Ok(holds) => {
                    if retention_holds.get_untracked() != holds {
                        set_retention_holds.set(holds);
                    }
                    if retention_error.get_untracked().is_some() {
                        set_retention_error.set(None);
                    }
                }
                Err(error) => {
                    set_retention_holds.set(Vec::new());
                    set_retention_error
                        .set(Some(format!("Failed to load retention holds: {error}")));
                }
            }
            if retention_scope.get_untracked().as_ref() != Some(&scope) {
                set_retention_scope.set(Some(scope));
            }
            transition_read_pending.set(false);
        });
    };

    Effect::new(move |_| {
        let _scope = (
            refresh_scope.get(),
            token.get(),
            tenant.get(),
            selected_transition.get(),
            selected_tab.get(),
        );
        refresh_transition_state();
    });

    let transition_scope_visible = Signal::derive(move || {
        let scope = refresh_scope.get();
        scope.is_ready()
            && scope.generation == initial_scope_generation
            && transition_scope.get()
                == Some((token.get(), tenant.get(), selected_transition.get()))
    });
    let retention_scope_visible = Signal::derive(move || {
        let scope = refresh_scope.get();
        scope.is_ready()
            && scope.generation == initial_scope_generation
            && retention_scope.get() == Some((token.get(), tenant.get(), selected_transition.get()))
    });

    let push_build_job = move |build: BuildJob| {
        set_active_build_state.set(Some(build.clone()));
        set_build_history_state.update(|history| {
            // A command receipt is not a complete, authorized history read.
            if let Some(history) = history {
                history.retain(|existing| existing.id != build.id);
                history.insert(0, build.clone());
                history.truncate(10);
            }
        });
    };

    let (catalog_request, set_catalog_request) = signal(0_u64);
    let catalog_pending = RwSignal::new(false);
    let refresh_marketplace_catalog = move |token_value: Option<String>,
                                            tenant_value: Option<String>,
                                            filters: CatalogFilters,
                                            silent: bool| {
        if !refresh_scope_current(&token_value, &tenant_value)
            || applied_catalog_filters.try_get_untracked().as_ref() != Some(&filters)
        {
            return;
        }
        let Some(request) = catalog_request
            .try_get_untracked()
            .and_then(|sequence| sequence.checked_add(1))
        else {
            set_form_state.set(FormState::with_form_error(
                "Catalog refresh limit reached. Reload the page.".to_string(),
            ));
            return;
        };
        set_catalog_request.set(request);
        catalog_pending.set(true);
        if !silent {
            set_catalog_refreshing.set(true);
        }
        spawn_local(async move {
            let response_is_current = || {
                accepts_module_refresh_response(
                    request,
                    catalog_request.try_get_untracked(),
                    refresh_scope_current(&token_value, &tenant_value),
                ) && applied_catalog_filters.try_get_untracked().as_ref() == Some(&filters)
            };
            if !response_is_current() {
                return;
            }
            let result = transport::fetch_marketplace_modules(
                token_value.clone(),
                tenant_value.clone(),
                normalize_catalog_filters(&filters),
            )
            .await;
            if !response_is_current() {
                return;
            }
            if let Ok(marketplace) = result {
                set_known_categories.update(|categories| {
                    for category in marketplace
                        .iter()
                        .map(|module| module.category.clone())
                        .filter(|category| !category.is_empty())
                    {
                        if !categories.contains(&category) {
                            categories.push(category);
                        }
                    }
                    categories.sort();
                    categories.dedup();
                });
                set_known_tags.update(|tags| {
                    for tag in marketplace
                        .iter()
                        .flat_map(|module| module.tags.iter().cloned())
                        .filter(|tag| !tag.is_empty())
                    {
                        if !tags.contains(&tag) {
                            tags.push(tag);
                        }
                    }
                    tags.sort();
                    tags.dedup();
                });
                set_known_sources.update(|sources| {
                    for source in marketplace
                        .iter()
                        .map(|module| module.source.clone())
                        .filter(|source| !source.is_empty())
                    {
                        if !sources.contains(&source) {
                            sources.push(source);
                        }
                    }
                    sources.sort();
                    sources.dedup();
                });
                set_marketplace_catalog.set(marketplace);
            } else if !silent || catalog_refreshing.try_get_untracked() == Some(true) {
                set_form_state.set(FormState::with_form_error(
                    "Failed to refresh Marketplace catalog.".to_string(),
                ));
            }
            let freshness = transport::fetch_marketplace_registry_freshness(
                token_value.clone(),
                tenant_value.clone(),
            )
            .await;
            if !response_is_current() {
                return;
            }
            if let Ok(freshness) = freshness {
                set_registry_freshness.set(freshness);
            }
            catalog_pending.set(false);
            set_catalog_refreshing.set(false);
        });
    };
    let (orchestration_request, set_orchestration_request) = signal(0_u64);
    let orchestration_pending = RwSignal::new(false);
    // These callbacks share both the workspace projection and the form feedback.
    // Serialize their admission synchronously, not via the rendered disabled state.
    let admission_busy = RwSignal::new(false);
    let artifact_inventory_epoch = RwSignal::new(0_u64);
    let mutation_busy = Signal::derive(move || {
        admission_busy.get()
            || loading_slug.get().is_some()
            || platform_loading_slug.get().is_some()
            || settings_loading_slug.get().is_some()
            || recovery_action_operation_id.get().is_some()
            || transition_command_busy.get()
    });
    let mutation_blocked = Signal::derive(move || {
        mutation_busy.get()
            || orchestration_pending.get()
            || recovery_refreshing.get()
            || !registry_confirmed.get()
            || tenant_reconciliation_required.get()
    });
    let can_start_mutation = move |token_value: &Option<String>, tenant_value: &Option<String>| {
        admits_workspace_mutation(
            refresh_scope_current(token_value, tenant_value),
            mutation_busy.try_get_untracked() != Some(false),
            orchestration_pending.try_get_untracked() != Some(false)
                || recovery_refreshing.try_get_untracked() != Some(false)
                || registry_confirmed.try_get_untracked() != Some(true)
                || tenant_reconciliation_required.try_get_untracked() != Some(false),
        )
    };
    // The catalog has one publisher, shared by polling and explicit filter changes.
    let tenant_toggle_blocked =
        Signal::derive(move || mutation_blocked.get() || !installed_composition_confirmed.get());
    let platform_mutation_blocked = Signal::derive(move || {
        mutation_blocked.get()
            || !active_build_confirmed.get()
            || !installed_composition_confirmed.get()
            || active_build_state.get().is_some()
    });
    let refresh_orchestration_state =
        move |token_value: Option<String>,
              tenant_value: Option<String>,
              filters: CatalogFilters,
              refresh_catalog: bool| {
            if !refresh_scope_current(&token_value, &tenant_value) {
                return;
            }
            let Some(request) = orchestration_request
                .try_get_untracked()
                .and_then(|sequence| sequence.checked_add(1))
            else {
                set_form_state.set(FormState::with_form_error(
                    "Module refresh limit reached. Reload the page.".to_string(),
                ));
                return;
            };
            set_orchestration_request.set(request);
            orchestration_pending.set(true);
            if refresh_catalog {
                refresh_marketplace_catalog(
                    token_value.clone(),
                    tenant_value.clone(),
                    filters,
                    true,
                );
            }
            let enabled_modules_for_refresh = enabled_modules.get_value();
            spawn_local(async move {
                let response_is_current = || {
                    accepts_module_refresh_response(
                        request,
                        orchestration_request.try_get_untracked(),
                        refresh_scope_current(&token_value, &tenant_value),
                    )
                };
                if !response_is_current() {
                    return;
                }
                let build =
                    transport::fetch_active_build(token_value.clone(), tenant_value.clone()).await;
                if !response_is_current() {
                    return;
                }
                match build {
                    Ok(build) => {
                        set_active_build_state.set(build);
                        active_build_confirmed.set(true);
                    }
                    Err(_) => {
                        active_build_confirmed.set(false);
                        set_active_build_state.set(None);
                    }
                }
                enabled_modules_for_refresh.refresh();
                let modules =
                    transport::fetch_modules(token_value.clone(), tenant_value.clone()).await;
                if !response_is_current() {
                    return;
                }
                // A first save in another session can create an override.
                // Read both projections before publishing either; independent
                // requests can straddle a concurrent owner mutation.
                let tenant_modules =
                    transport::fetch_tenant_modules(token_value.clone(), tenant_value.clone())
                        .await;
                if !response_is_current() {
                    return;
                }
                let installed_result =
                    transport::fetch_installed_modules(token_value.clone(), tenant_value.clone())
                        .await;
                if !response_is_current() {
                    return;
                }
                let installed = installed_result.as_ref().ok().map(Vec::as_slice);
                match (modules, tenant_modules) {
                    (Ok(modules), Ok(tenant_modules))
                        if acknowledged_lifecycle_revisions.with_untracked(|acknowledged| {
                            tenant_projections_current(
                                &modules,
                                &tenant_modules,
                                installed,
                                acknowledged,
                            )
                        }) =>
                    {
                        set_module_list.set(modules);
                        set_tenant_module_list.set(tenant_modules);
                        registry_confirmed.set(true);
                        tenant_reconciliation_required.set(false);
                        tenant_reconciliation_error.set(None);
                        // Keep the acknowledged floor for this mount; a later
                        // replica response must never regress a confirmed write.
                    }
                    (registry, overrides) => {
                        registry_confirmed.set(false);
                        tenant_reconciliation_required.set(true);
                        let detail = registry.err().or_else(|| overrides.err()).map_or_else(
                            || "Registry and tenant settings have not reached the same acknowledged revision.".to_string(),
                            |error| error.to_string(),
                        );
                        tenant_reconciliation_error.set(Some(format!(
                            "Unable to reconcile tenant module state: {detail} Writes remain blocked."
                        )));
                    }
                }
                match installed_result {
                    Ok(modules) => {
                        set_installed_module_list.set(modules);
                        installed_composition_confirmed.set(true);
                    }
                    Err(error) => {
                        installed_composition_confirmed.set(false);
                        set_form_state.set(FormState::with_form_error(format!(
                            "Failed to refresh installed modules: {error}"
                        )));
                    }
                }
                let snapshot = transport::fetch_module_composition_snapshot(
                    token_value.clone(),
                    tenant_value.clone(),
                )
                .await;
                if !response_is_current() {
                    return;
                }
                match snapshot {
                    Ok(snapshot) => set_composition_revision.set(Some(snapshot.revision)),
                    Err(_) => set_composition_revision.set(None),
                }
                let history = transport::fetch_build_history(
                    token_value.clone(),
                    tenant_value.clone(),
                    10,
                    0,
                )
                .await;
                if !response_is_current() {
                    return;
                }
                // A failed/forbidden read must clear previous host-global rows.
                set_build_history_state.set(history.ok());
                orchestration_pending.set(false);
            });
        };

    let on_admission_settled = Callback::new(move |()| {
        let token_value = token.get_untracked();
        let tenant_value = tenant.get_untracked();
        if refresh_scope_current(&token_value, &tenant_value) {
            tenant_reconciliation_required.set(true);
            refresh_orchestration_state(
                token_value,
                tenant_value,
                applied_catalog_filters.get_untracked(),
                true,
            );
            refresh_transition_state();
            artifact_inventory_epoch.update(|epoch| *epoch = epoch.saturating_add(1));
        }
    });

    let transition_action_blocked = Signal::derive(move || {
        mutation_blocked.get()
            || transition_read_pending.get()
            || !transition_scope_visible.get()
            || transition_error.get().is_some()
    });
    let on_transition_action = Callback::new(
        move |(operation_id, revision, action): (String, i64, TransitionAction)| {
            let token_value = token.get_untracked();
            let tenant_value = tenant.get_untracked();
            if !can_start_mutation(&token_value, &tenant_value)
                || transition_action_blocked.try_get_untracked() != Some(false)
            {
                return;
            }
            let valid = active_transitions.with_untracked(|items| {
                items.iter().any(|item| {
                    item.operation_id == operation_id
                        && item.revision == revision
                        && transition_action_available(item, &action)
                })
            });
            if !valid {
                transition_action_error.set(Some(
                    "Transition checkpoint changed. Refresh and review before retrying."
                        .to_string(),
                ));
                return;
            }
            let identity =
                transition_command_identity(operation_id.clone(), revision, action.clone());
            let Some(key) =
                transition_keys.try_update(|keys| retained_command_key(keys, identity.clone()))
            else {
                return;
            };
            transition_command_busy.set(true);
            set_success_message.set(None);
            transition_action_error.set(None);
            tenant_reconciliation_required.set(true);
            spawn_local(async move {
                if !refresh_scope_current(&token_value, &tenant_value) {
                    return;
                }
                let result = match action {
                    TransitionAction::Finalize => transport::finalize_module_transition(
                        token_value.clone(),
                        tenant_value.clone(),
                        operation_id.clone(),
                        revision,
                        key,
                    )
                    .await
                    .map(|checkpoint| {
                        checkpoint.operation_id == operation_id && checkpoint.revision >= revision
                    }),
                    TransitionAction::Rollback(reason) => transport::rollback_module_transition(
                        token_value.clone(),
                        tenant_value.clone(),
                        operation_id,
                        revision,
                        reason,
                        key,
                    )
                    .await
                    .map(|_| true),
                };
                if !refresh_scope_current(&token_value, &tenant_value) {
                    return;
                }
                match result {
                Ok(true) => {
                    transition_keys.update(|keys| { keys.remove(&identity); });
                    set_success_message.set(Some("Transition command confirmed".to_string()));
                }
                Ok(false) => transition_action_error.set(Some("Transition receipt did not match the command; reconciling owner state.".to_string())),
                Err(error) => transition_action_error.set(Some(format!("Transition outcome not confirmed: {error}. Review the owner checkpoint before retrying."))),
            }
                refresh_orchestration_state(
                    token_value,
                    tenant_value,
                    applied_catalog_filters.get_untracked(),
                    true,
                );
                transition_command_busy.set(false);
                refresh_transition_state();
            });
        },
    );

    let recovery_request = RwSignal::new(0_u64);
    let refresh_module_recovery_plans =
        move |token_value: Option<String>, tenant_value: Option<String>| {
            if !refresh_scope_current(&token_value, &tenant_value) {
                return;
            }
            let Some(request) = recovery_request
                .try_get_untracked()
                .and_then(|value| value.checked_add(1))
            else {
                return;
            };
            recovery_request.set(request);
            set_recovery_refreshing.set(true);
            spawn_local(async move {
                let result = transport::failed_module_operation_recovery_plans(
                    None,
                    Some(10),
                    token_value.clone(),
                    tenant_value.clone(),
                )
                .await;
                if !accepts_module_refresh_response(
                    request,
                    recovery_request.try_get_untracked(),
                    refresh_scope_current(&token_value, &tenant_value),
                ) {
                    return;
                }
                match result {
                    Ok(plans) => {
                        set_failed_recovery_plans.set(plans);
                        recovery_confirmed.set(true);
                    }
                    Err(err) => {
                        recovery_confirmed.set(false);
                        set_failed_recovery_plans.set(Vec::new());
                        set_form_state.set(FormState::with_form_error(format!(
                            "Lifecycle recovery plans are unavailable: {err}"
                        )));
                    }
                }
                set_recovery_refreshing.set(false);
            });
        };

    #[cfg(target_arch = "wasm32")]
    {
        let socket = StoredValue::new_local(None::<BuildProgressSocket>);
        let retry_allowed = StoredValue::new(true);
        let ticks = StoredValue::new(0_u8);
        let hint_pending = StoredValue::new(false);
        // Coalesce any number of hints into the next polling tick. Broadcast
        // payloads never overwrite owner-issued state or multiply API calls.
        let connect =
            move |token_value: Option<String>, tenant_value: Option<String>, locale: &str| {
                if !refresh_scope_current(&token_value, &tenant_value) {
                    return None;
                }
                let token = token_value.clone()?;
                let tenant = tenant_value.clone()?;
                BuildProgressSocket::connect(
                    &token,
                    &tenant,
                    locale,
                    move || refresh_scope_current(&token_value, &tenant_value),
                    move || hint_pending.set_value(true),
                )
            };
        // Scope replacement and component cleanup both release handlers before
        // dropping closures. Locale is taken from the host's current context.
        Effect::new(move |_| {
            let scope = refresh_scope.get();
            let token_value = token.get();
            let tenant_value = tenant.get();
            let locale = i18n.current().as_str();
            socket.set_value(None);
            ticks.set_value(0);
            hint_pending.set_value(false);
            retry_allowed.set_value(true);
            if scope.is_ready() && scope.generation == initial_scope_generation {
                socket.set_value(connect(token_value, tenant_value, locale));
            }
        });

        // leptos-use owns and clears the interval on component cleanup.
        use_interval_fn(
            move || {
                let token_value = token.get_untracked();
                let tenant_value = tenant.get_untracked();
                if !refresh_scope_current(&token_value, &tenant_value) {
                    socket.set_value(None);
                    return;
                }
                if selected_tab.try_get_untracked() == Some(ModulesTab::Updates)
                    && transition_read_pending.try_get_untracked() == Some(false)
                    && mutation_busy.try_get_untracked() == Some(false)
                {
                    refresh_transition_state();
                }
                let tick = (ticks.get_value() + 1) % 6;
                ticks.set_value(tick);
                socket.update_value(|slot| {
                    let maintenance = slot.as_mut().map(BuildProgressSocket::maintenance);
                    match maintenance {
                        Some(SocketMaintenance::Stop) => {
                            retry_allowed.set_value(false);
                            *slot = None;
                        }
                        Some(SocketMaintenance::Retry) => *slot = None,
                        _ => {}
                    }
                });
                // Bounded reconnect (at most once per 30 seconds), no retry for
                // explicit rejection/completion until a new mounted scope.
                if tick == 0 && retry_allowed.get_value() && socket.with_value(Option::is_none) {
                    socket.set_value(connect(
                        token_value.clone(),
                        tenant_value.clone(),
                        i18n.current().as_str(),
                    ));
                }
                // Broadcast streams are lossy and ACK is not a subscription receipt.
                // Always reconcile active builds; also discover external builds while idle.
                let active = active_build_state
                    .try_get_untracked()
                    .flatten()
                    .as_ref()
                    .is_some_and(is_build_active);
                if build_poll_due(
                    active,
                    hint_pending.get_value(),
                    tick == 0,
                    orchestration_pending.try_get_untracked() != Some(false)
                        || mutation_busy.try_get_untracked() != Some(false),
                ) {
                    hint_pending.set_value(false);
                    refresh_orchestration_state(
                        token_value.clone(),
                        tenant_value.clone(),
                        applied_catalog_filters.get_untracked(),
                        catalog_pending.try_get_untracked() == Some(false),
                    );
                    if (active || tick == 0)
                        && recovery_refreshing.try_get_untracked() == Some(false)
                    {
                        refresh_module_recovery_plans(token_value, tenant_value);
                    }
                }
            },
            5000,
        );
        on_cleanup(move || socket.set_value(None));
    }

    Effect::new(move |_| {
        let current_query = query.get();
        let module_from_query = current_query
            .get("module_slug")
            .or_else(|| current_query.get("module"));
        if module_from_query != selected_module_slug.get() {
            set_selected_module_slug.set(module_from_query.clone());
            if module_from_query.is_none() {
                set_selected_module_detail.set(None);
                set_module_detail_loading.set(false);
            }
        }
    });

    let lifecycle_command_keys =
        RwSignal::new(HashMap::<(String, String, i64, String), String>::new());
    let module_list_for_toggle = module_list;
    let on_toggle = Callback::new(move |(slug, enabled): (String, bool)| {
        let token_val = token.get_untracked();
        let tenant_val = tenant.get_untracked();
        if !can_start_mutation(&token_val, &tenant_val)
            || installed_composition_confirmed.try_get_untracked() != Some(true)
        {
            return;
        }
        let Some(expected_revision) = module_list_for_toggle
            .get_untracked()
            .into_iter()
            .find(|module| module.module_slug == slug)
            .map(|module| module.lifecycle_revision)
        else {
            set_form_state.set(FormState::with_form_error(
                "The module lifecycle revision is unavailable. Refresh and try again.".to_string(),
            ));
            return;
        };
        let slug_clone = slug.clone();
        let identity = (
            "toggle".to_string(),
            slug.clone(),
            expected_revision,
            enabled.to_string(),
        );
        let Some(idempotency_key) =
            lifecycle_command_keys.try_update(|keys| retained_command_key(keys, identity.clone()))
        else {
            return;
        };
        tenant_reconciliation_required.set(true);
        set_loading_slug.set(Some(slug.clone()));
        set_form_state.set(FormState::idle());
        set_success_message.set(None);
        spawn_local(async move {
            if !refresh_scope_current(&token_val, &tenant_val) {
                return;
            }
            set_form_state.set(FormState::submitting());
            let result = transport::toggle_module(
                slug_clone.clone(),
                enabled,
                expected_revision,
                idempotency_key,
                token_val.clone(),
                tenant_val.clone(),
            )
            .await;
            if !refresh_scope_current(&token_val, &tenant_val) {
                return;
            }
            match result {
                Ok(result)
                    if result.module_slug != slug_clone
                        || result.enabled != enabled
                        || result.revision < expected_revision =>
                {
                    set_form_state.set(FormState::with_form_error(
                        "Toggle response did not match the requested module; reconciling owner state.".to_string(),
                    ));
                }
                Ok(result) => {
                    acknowledged_lifecycle_revisions.update(|revisions| {
                        remember_lifecycle_receipt(revisions, &result.module_slug, result.revision);
                    });
                    lifecycle_command_keys.update(|keys| {
                        keys.remove(&identity);
                    });
                    set_form_state.set(FormState::idle());
                    set_tenant_module_list.update(|modules: &mut Vec<TenantModule>| {
                        let module = TenantModule {
                            module_slug: result.module_slug.clone(),
                            enabled: result.enabled,
                            settings: result.settings.clone(),
                            revision: result.revision,
                        };
                        if let Some(existing) = modules
                            .iter_mut()
                            .find(|existing| existing.module_slug == module.module_slug)
                        {
                            if module.revision > existing.revision {
                                *existing = module;
                            }
                        } else {
                            modules.push(module);
                            modules.sort_by(|left, right| left.module_slug.cmp(&right.module_slug));
                        }
                    });
                    let status = if result.enabled {
                        i18n.translate("modules.toast.enabled")
                    } else {
                        i18n.translate("modules.toast.disabled")
                    };
                    set_success_message.set(Some(status.to_string()));
                }
                Err(err) => {
                    set_form_state.set(FormState::with_form_error(format!(
                        "Operation outcome not confirmed: {err}. Review the refreshed owner state before submitting another command."
                    )));
                }
            }
            refresh_orchestration_state(
                token_val.clone(),
                tenant_val.clone(),
                applied_catalog_filters.get_untracked(),
                true,
            );
            refresh_module_recovery_plans(token_val, tenant_val);
            set_loading_slug.set(None);
        });
    });

    let on_refresh_recovery_plans = Callback::new(move |_| {
        if mutation_busy.try_get_untracked() != Some(false)
            || recovery_refreshing.try_get_untracked() != Some(false)
        {
            return;
        }
        let token_value = token.get_untracked();
        let tenant_value = tenant.get();
        refresh_module_recovery_plans(token_value, tenant_value);
    });

    let recovery_commands = RwSignal::new(RecoveryCommands::new());
    let module_list_for_retry = module_list;
    let failed_recovery_plans_for_retry = failed_recovery_plans;
    let on_retry_recovery = Callback::new(move |operation_id: String| {
        let token_val = token.get_untracked();
        let tenant_val = tenant.get_untracked();
        if !can_start_mutation(&token_val, &tenant_val)
            || recovery_confirmed.try_get_untracked() != Some(true)
        {
            return;
        }
        let Some(module_slug) = failed_recovery_plans_for_retry
            .get_untracked()
            .into_iter()
            .find(|plan| plan.operation_id == operation_id && plan.retryable)
            .map(|plan| plan.module_slug)
        else {
            set_form_state.set(FormState::with_form_error(
                "The selected recovery operation is no longer available. Refresh and try again."
                    .to_string(),
            ));
            return;
        };
        let Some(expected_revision) = module_list_for_retry
            .get_untracked()
            .into_iter()
            .find(|module| module.module_slug == module_slug)
            .map(|module| module.lifecycle_revision)
        else {
            set_form_state.set(FormState::with_form_error(
                "The module lifecycle revision is unavailable. Refresh and try again.".to_string(),
            ));
            return;
        };
        let operation_id_for_call = operation_id.clone();
        let command_id = (operation_id.clone(), RecoveryCommandKind::Retry);
        let Some((expected_revision, idempotency_key)) = recovery_commands.try_update(|commands| {
            retained_recovery_command(commands, command_id.clone(), expected_revision)
        }) else {
            return;
        };
        set_form_state.set(FormState::idle());
        set_success_message.set(None);
        tenant_reconciliation_required.set(true);
        set_recovery_action_operation_id.set(Some(operation_id.clone()));
        spawn_local(async move {
            if !refresh_scope_current(&token_val, &tenant_val) {
                return;
            }
            let result = transport::retry_failed_module_operation_post_hook(
                operation_id_for_call.clone(),
                idempotency_key,
                expected_revision,
                token_val.clone(),
                tenant_val.clone(),
            )
            .await;
            if !refresh_scope_current(&token_val, &tenant_val) {
                return;
            }
            match result {
                Ok(plan)
                    if plan.operation_id != operation_id_for_call
                        || plan.module_slug != module_slug =>
                {
                    set_form_state.set(FormState::with_form_error(
                        "Recovery receipt did not match the requested operation.".to_string(),
                    ));
                }
                Ok(plan) => {
                    set_form_state.set(FormState::idle());
                    recovery_commands.update(|commands| {
                        commands.remove(&command_id);
                    });
                    set_failed_recovery_plans.update(|plans| {
                        plans.retain(|existing| existing.operation_id != plan.operation_id);
                        if plan.retryable {
                            plans.insert(0, plan.clone());
                        }
                    });
                    set_success_message.set(Some(format!(
                        "Recovery retry processed for {}",
                        plan.module_slug
                    )));
                }
                Err(err) => {
                    set_form_state.set(FormState::with_form_error(format!(
                        "Operation outcome not confirmed: {err}. Review the refreshed owner state before submitting another command."
                    )));
                }
            }
            refresh_orchestration_state(
                token_val.clone(),
                tenant_val.clone(),
                applied_catalog_filters.get_untracked(),
                true,
            );
            refresh_module_recovery_plans(token_val, tenant_val);
            set_recovery_action_operation_id.set(None);
        });
    });

    let module_list_for_compensation = module_list;
    let failed_recovery_plans_for_compensation = failed_recovery_plans;
    let on_compensate_recovery = Callback::new(move |operation_id: String| {
        let token_val = token.get_untracked();
        let tenant_val = tenant.get_untracked();
        if !can_start_mutation(&token_val, &tenant_val)
            || recovery_confirmed.try_get_untracked() != Some(true)
        {
            return;
        }
        let Some(module_slug) = failed_recovery_plans_for_compensation
            .get_untracked()
            .into_iter()
            .find(|plan| {
                plan.operation_id == operation_id
                    && plan.retryable
                    && plan.issue == "post_hook_failed"
            })
            .map(|plan| plan.module_slug)
        else {
            set_form_state.set(FormState::with_form_error(
                "The selected recovery operation is no longer available. Refresh and try again."
                    .to_string(),
            ));
            return;
        };
        let Some(expected_revision) = module_list_for_compensation
            .get_untracked()
            .into_iter()
            .find(|module| module.module_slug == module_slug)
            .map(|module| module.lifecycle_revision)
        else {
            set_form_state.set(FormState::with_form_error(
                "The module lifecycle revision is unavailable. Refresh and try again.".to_string(),
            ));
            return;
        };
        let operation_id_for_call = operation_id.clone();
        let command_id = (operation_id.clone(), RecoveryCommandKind::Compensate);
        let Some((expected_revision, idempotency_key)) = recovery_commands.try_update(|commands| {
            retained_recovery_command(commands, command_id.clone(), expected_revision)
        }) else {
            return;
        };
        set_form_state.set(FormState::idle());
        set_success_message.set(None);
        tenant_reconciliation_required.set(true);
        set_recovery_action_operation_id.set(Some(operation_id.clone()));
        spawn_local(async move {
            if !refresh_scope_current(&token_val, &tenant_val) {
                return;
            }
            let result = transport::compensate_failed_module_operation(
                operation_id_for_call.clone(),
                idempotency_key,
                expected_revision,
                token_val.clone(),
                tenant_val.clone(),
            )
            .await;
            if !refresh_scope_current(&token_val, &tenant_val) {
                return;
            }
            match result {
                Ok(module)
                    if module.module_slug != module_slug || module.revision < expected_revision =>
                {
                    set_form_state.set(FormState::with_form_error(
                        "Compensation response did not match the requested module.".to_string(),
                    ));
                }
                Ok(module) => {
                    acknowledged_lifecycle_revisions.update(|revisions| {
                        remember_lifecycle_receipt(revisions, &module.module_slug, module.revision);
                    });
                    set_form_state.set(FormState::idle());
                    recovery_commands.update(|commands| {
                        commands.remove(&command_id);
                    });
                    set_tenant_module_list.update(|modules: &mut Vec<TenantModule>| {
                        if let Some(existing) = modules
                            .iter_mut()
                            .find(|existing| existing.module_slug == module.module_slug)
                        {
                            if module.revision > existing.revision {
                                *existing = module.clone();
                            }
                        } else {
                            modules.push(module.clone());
                            modules.sort_by(|left, right| left.module_slug.cmp(&right.module_slug));
                        }
                    });
                    set_success_message.set(Some(format!(
                        "Compensation applied for {}",
                        module.module_slug
                    )));
                }
                Err(err) => {
                    set_form_state.set(FormState::with_form_error(format!(
                        "Operation outcome not confirmed: {err}. Review the refreshed owner state before submitting another command."
                    )));
                }
            }
            refresh_orchestration_state(
                token_val.clone(),
                tenant_val.clone(),
                applied_catalog_filters.get_untracked(),
                true,
            );
            refresh_module_recovery_plans(token_val, tenant_val);
            set_recovery_action_operation_id.set(None);
        });
    });

    let commit_install = Callback::new(
        move |(slug, version, expected_revision): (String, String, i64)| {
            let token_val = token.get_untracked();
            let tenant_val = tenant.get_untracked();
            if !can_start_mutation(&token_val, &tenant_val) {
                return;
            }
            if expected_revision <= 0
                || platform_mutation_blocked.try_get_untracked() != Some(false)
            {
                return;
            }
            let slug_clone = slug.clone();
            set_platform_loading_slug.set(Some(slug.clone()));
            set_form_state.set(FormState::idle());
            set_success_message.set(None);
            let identity = (
                "install".to_string(),
                slug.clone(),
                expected_revision,
                version.clone(),
            );
            let Some(idempotency_key) = lifecycle_command_keys
                .try_update(|keys| retained_command_key(keys, identity.clone()))
            else {
                return;
            };
            spawn_local(async move {
                if !refresh_scope_current(&token_val, &tenant_val) {
                    return;
                }
                set_form_state.set(FormState::submitting());
                let result = transport::install_module(
                    slug_clone.clone(),
                    version,
                    expected_revision,
                    idempotency_key,
                    token_val.clone(),
                    tenant_val.clone(),
                )
                .await;
                if !refresh_scope_current(&token_val, &tenant_val) {
                    return;
                }
                match result {
                    Ok(build) => {
                        lifecycle_command_keys.update(|keys| {
                            keys.remove(&identity);
                        });
                        set_form_state.set(FormState::idle());
                        let candidate = is_candidate_build(&build);
                        if !candidate {
                            set_composition_revision.set(Some(build.manifest_revision));
                            set_selected_tab.set(ModulesTab::Installed);
                        }
                        push_build_job(build);
                        set_success_message.set(Some(if candidate {
                        format!("Candidate install requested for {slug_clone}. The running platform is unchanged.")
                    } else {
                        format!("Install queued for {slug_clone}")
                    }));
                    }
                    Err(err) => {
                        set_form_state.set(FormState::with_form_error(format!(
                            "Operation outcome not confirmed: {err}. Review the refreshed owner state before submitting another command."
                        )));
                    }
                }
                refresh_orchestration_state(
                    token_val.clone(),
                    tenant_val.clone(),
                    applied_catalog_filters.get_untracked(),
                    true,
                );
                set_platform_loading_slug.set(None);
            });
        },
    );
    let commit_uninstall = Callback::new(move |(slug, expected_revision): (String, i64)| {
        let token_val = token.get_untracked();
        let tenant_val = tenant.get_untracked();
        if !can_start_mutation(&token_val, &tenant_val) {
            return;
        }
        if expected_revision <= 0 || platform_mutation_blocked.try_get_untracked() != Some(false) {
            return;
        }
        let slug_clone = slug.clone();
        set_platform_loading_slug.set(Some(slug.clone()));
        set_form_state.set(FormState::idle());
        set_success_message.set(None);
        let identity = (
            "uninstall".to_string(),
            slug.clone(),
            expected_revision,
            String::new(),
        );
        let Some(idempotency_key) =
            lifecycle_command_keys.try_update(|keys| retained_command_key(keys, identity.clone()))
        else {
            return;
        };
        spawn_local(async move {
            if !refresh_scope_current(&token_val, &tenant_val) {
                return;
            }
            set_form_state.set(FormState::submitting());
            let result = transport::uninstall_module(
                slug_clone.clone(),
                expected_revision,
                idempotency_key,
                token_val.clone(),
                tenant_val.clone(),
            )
            .await;
            if !refresh_scope_current(&token_val, &tenant_val) {
                return;
            }
            match result {
                Ok(build) => {
                    lifecycle_command_keys.update(|keys| {
                        keys.remove(&identity);
                    });
                    set_form_state.set(FormState::idle());
                    let candidate = is_candidate_build(&build);
                    if !candidate {
                        set_composition_revision.set(Some(build.manifest_revision));
                    }
                    push_build_job(build);
                    set_success_message.set(Some(if candidate {
                        format!("Candidate uninstall requested for {slug_clone}. The running platform is unchanged.")
                    } else {
                        format!("Uninstall queued for {slug_clone}")
                    }));
                }
                Err(err) => {
                    set_form_state.set(FormState::with_form_error(format!(
                        "Operation outcome not confirmed: {err}. Review the refreshed owner state before submitting another command."
                    )));
                }
            }
            refresh_orchestration_state(
                token_val.clone(),
                tenant_val.clone(),
                applied_catalog_filters.get_untracked(),
                true,
            );
            set_platform_loading_slug.set(None);
        });
    });

    let pending_composition_change = RwSignal::new(None::<PendingCompositionChange>);
    let preview_auth_scope = RwSignal::new(None);
    // Discard the preview when the operator's auth scope changes.
    Effect::new(move |_| {
        let _scope = (refresh_scope.get(), token.get(), tenant.get());
        pending_composition_change.set(None);
    });
    let request_dependency_preview = Callback::new(move |change: CompositionChange| {
        let id = uuid::Uuid::new_v4();
        let slug = change.slug().to_owned();
        let action = change.action();
        let version = change.version();
        let auth = token.get_untracked();
        let tenant_slug = tenant.get_untracked();
        if !can_start_mutation(&auth, &tenant_slug)
            || platform_mutation_blocked.try_get_untracked() != Some(false)
        {
            return;
        }
        preview_auth_scope.set(Some((auth.clone(), tenant_slug.clone())));
        pending_composition_change.set(Some(PendingCompositionChange {
            id,
            change,
            result: None,
        }));
        spawn_local(async move {
            let result = transport::fetch_module_dependency_preview(
                slug,
                action,
                version,
                auth.clone(),
                tenant_slug.clone(),
            )
            .await
            .map_err(|error| error.to_string());
            if refresh_scope_current(&auth, &tenant_slug) {
                pending_composition_change.update(|current| {
                    if let Some(current) = current.as_mut().filter(|current| current.id == id) {
                        current.result = Some(result);
                    }
                });
            }
        });
    });
    let on_install = Callback::new(move |(slug, version): (String, String)| {
        request_dependency_preview.run(CompositionChange::Install(slug, version));
    });
    let on_uninstall = Callback::new(move |slug: String| {
        request_dependency_preview.run(CompositionChange::Uninstall(slug));
    });
    let confirm_dependency_preview = Callback::new(move |()| {
        let scope = (token.get_untracked(), tenant.get_untracked());
        if !can_start_mutation(&scope.0, &scope.1)
            || !preview_auth_scope.with_untracked(|current| current.as_ref() == Some(&scope))
            || platform_mutation_blocked.try_get_untracked() != Some(false)
        {
            return;
        }
        let Some(preview) = pending_composition_change.get_untracked() else {
            return;
        };
        let Some(revision) = preview
            .revision_to_confirm()
            .filter(|revision| *revision > 0)
        else {
            return;
        };
        pending_composition_change.set(None);
        match preview.change {
            CompositionChange::Install(slug, version) => {
                commit_install.run((slug, version, revision))
            }
            CompositionChange::Uninstall(slug) => commit_uninstall.run((slug, revision)),
        }
    });

    let on_upgrade = Callback::new(move |(slug, version): (String, String)| {
        let token_val = token.get_untracked();
        let tenant_val = tenant.get_untracked();
        if !can_start_mutation(&token_val, &tenant_val) {
            return;
        }
        if platform_mutation_blocked.try_get_untracked() != Some(false) {
            return;
        }
        let slug_clone = slug.clone();
        set_platform_loading_slug.set(Some(slug.clone()));
        set_form_state.set(FormState::idle());
        set_success_message.set(None);
        let Some(expected_revision) = composition_revision
            .get_untracked()
            .filter(|revision| *revision > 0)
        else {
            set_form_state.set(FormState::with_form_error(
                "The platform composition revision is unavailable. Refresh and try again."
                    .to_string(),
            ));
            set_platform_loading_slug.set(None);
            return;
        };
        let identity = (
            "upgrade".to_string(),
            slug.clone(),
            expected_revision,
            version.clone(),
        );
        let Some(idempotency_key) =
            lifecycle_command_keys.try_update(|keys| retained_command_key(keys, identity.clone()))
        else {
            return;
        };
        spawn_local(async move {
            if !refresh_scope_current(&token_val, &tenant_val) {
                return;
            }
            set_form_state.set(FormState::submitting());
            let result = transport::upgrade_module(
                slug_clone.clone(),
                version,
                expected_revision,
                idempotency_key,
                token_val.clone(),
                tenant_val.clone(),
            )
            .await;
            if !refresh_scope_current(&token_val, &tenant_val) {
                return;
            }
            match result {
                Ok(build) => {
                    lifecycle_command_keys.update(|keys| {
                        keys.remove(&identity);
                    });
                    set_form_state.set(FormState::idle());
                    let candidate = is_candidate_build(&build);
                    if !candidate {
                        set_composition_revision.set(Some(build.manifest_revision));
                    }
                    push_build_job(build);
                    set_success_message.set(Some(if candidate {
                        format!("Candidate upgrade requested for {slug_clone}. The running platform is unchanged.")
                    } else {
                        format!("Upgrade queued for {slug_clone}")
                    }));
                }
                Err(err) => {
                    set_form_state.set(FormState::with_form_error(format!(
                        "Operation outcome not confirmed: {err}. Review the refreshed owner state before submitting another command."
                    )));
                }
            }
            refresh_orchestration_state(
                token_val.clone(),
                tenant_val.clone(),
                applied_catalog_filters.get_untracked(),
                true,
            );
            set_platform_loading_slug.set(None);
        });
    });

    let selected_tenant_module = Signal::derive(move || {
        selected_module_slug.get().and_then(|slug| {
            tenant_module_list
                .get()
                .into_iter()
                .find(|module| module.module_slug == slug)
        })
    });
    let selected_settings_schema = Signal::derive(move || {
        let slug = selected_module_slug.get();
        selected_module_detail
            .get()
            .filter(|module| Some(&module.slug) == slug.as_ref())
            .map(|module| module.settings_schema)
            .unwrap_or_default()
    });
    let current_settings_scope = Signal::derive(move || {
        selected_module_slug.get().map(|slug| {
            (
                slug,
                selected_tenant_module.get(),
                selected_settings_schema.get(),
            )
        })
    });
    let settings_draft_current = Signal::derive(move || {
        let current = current_settings_scope.get();
        current.is_some() && settings_draft_scope.get() == current
    });
    let settings_draft_conflict = Signal::derive(move || {
        if !settings_draft_dirty.get() || settings_draft_current.get() {
            return false;
        }
        matches!(
            (settings_draft_scope.get(), current_settings_scope.get()),
            (Some(previous), Some(current)) if previous.0 == current.0
        )
    });
    let effective_settings_modules = crate::app::providers::enabled_modules::use_enabled_modules();
    let settings_form_schema = Signal::derive(move || {
        if settings_draft_conflict.get() {
            settings_draft_scope
                .get()
                .map(|(_, _, schema)| schema)
                .unwrap_or_default()
        } else {
            selected_settings_schema.get()
        }
    });
    let settings_display_schema = Signal::derive(move || {
        visible_settings_schema(
            &settings_form_schema.get(),
            &effective_settings_modules.get(),
        )
    });
    let settings_hide_raw = Signal::derive(move || {
        settings_form_schema.get().len() != settings_display_schema.get().len()
    });
    let settings_snapshot_invalid = Signal::derive(move || {
        validate_settings_snapshot(
            &selected_settings_schema.get(),
            selected_tenant_module.get().as_ref(),
        )
        .is_err()
    });
    let settings_editable = Signal::derive(move || {
        let scope = auth_for_edit.client_scope();
        if !scope.is_ready()
            || scope.generation != initial_scope_generation
            || mutation_blocked.get()
            || settings_snapshot_invalid.get()
            || !settings_draft_current.get()
            || module_detail_loading.get()
            || (settings_hide_raw.get()
                && !schema_supports_generated_form(&settings_display_schema.get()))
        {
            return false;
        }
        let Some(slug) = selected_module_slug.get() else {
            return false;
        };

        module_list
            .get()
            .into_iter()
            .find(|module| module.module_slug == slug)
            .is_some_and(|module| module.enabled || module.is_core())
    });
    let settings_form_supported =
        Signal::derive(move || schema_supports_generated_form(&settings_display_schema.get()));
    let settings_saving = Signal::derive(move || settings_loading_slug.get().is_some());
    Effect::new(move |_| {
        let next = current_settings_scope.get();
        let previous = settings_draft_scope.get_untracked();
        let dirty = settings_draft_dirty.get_untracked();
        if !should_reset_settings_draft(previous.as_ref(), next.as_ref(), dirty) {
            return;
        }
        let switched =
            previous.as_ref().map(|scope| &scope.0) != next.as_ref().map(|scope| &scope.0);
        if switched {
            let outgoing = previous
                .as_ref()
                .filter(|_| dirty)
                .map(|scope| StoredSettingsDraft {
                    scope: scope.clone(),
                    raw: module_settings_draft.get_untracked(),
                    fields: module_settings_form_draft.get_untracked(),
                });
            let mut drafts = settings_draft_cache.get_untracked();
            let restored = switch_cached_settings_draft(
                &mut drafts,
                outgoing,
                next.as_ref().map(|scope| scope.0.as_str()),
            );
            set_settings_draft_cache.set(drafts);
            if let Some(draft) = restored {
                set_module_settings_form_draft.set(draft.fields);
                set_module_settings_draft.set(draft.raw);
                set_settings_draft_dirty.set(true);
                set_settings_draft_scope.set(Some(draft.scope));
                return;
            }
        }
        let draft = next
            .as_ref()
            .and_then(|(_, tenant_module, schema)| {
                build_settings_form_draft(schema, tenant_module.as_ref()).ok()
            })
            .unwrap_or_default();
        let raw = next
            .as_ref()
            .and_then(|(_, tenant_module, _)| tenant_module.as_ref())
            .map(|module| pretty_json(&module.settings))
            .unwrap_or_else(|| "{}".to_string());
        set_module_settings_form_draft.set(draft);
        set_module_settings_draft.set(raw);
        set_settings_draft_dirty.set(false);
        set_settings_draft_scope.set(next);
    });
    let on_settings_input = Callback::new(move |value: String| {
        set_settings_draft_dirty.set(true);
        set_module_settings_draft.set(value);
    });
    let on_settings_field_input = Callback::new(move |(key, value): (String, String)| {
        set_settings_draft_dirty.set(true);
        set_module_settings_form_draft.update(|draft: &mut HashMap<String, String>| {
            draft.insert(key, value);
        });
    });
    let on_discard_settings_draft = Callback::new(move |_| {
        let scope = auth_for_reload.client_scope_untracked();
        if !scope.is_ready()
            || scope.generation != initial_scope_generation
            || settings_saving.get_untracked()
            || module_detail_loading.get_untracked()
        {
            return;
        }
        let Some((slug, tenant_module, schema)) = current_settings_scope.get_untracked() else {
            return;
        };
        let draft = build_settings_form_draft(&schema, tenant_module.as_ref()).unwrap_or_default();
        let raw = tenant_module
            .as_ref()
            .map(|module| pretty_json(&module.settings))
            .unwrap_or_else(|| "{}".to_string());
        set_module_settings_form_draft.set(draft);
        set_module_settings_draft.set(raw);
        set_settings_draft_dirty.set(false);
        set_settings_draft_scope.set(Some((slug, tenant_module, schema)));
    });
    let on_save_settings = Callback::new(move |_| {
        let token_val = token.get_untracked();
        let tenant_val = tenant.get_untracked();
        if !can_start_mutation(&token_val, &tenant_val) {
            return;
        }
        let Some(slug) = selected_module_slug.get() else {
            return;
        };
        let scope = auth_for_save.client_scope();
        let tenant_module = selected_tenant_module.get_untracked();
        let schema = selected_settings_schema.get_untracked();
        if !scope.is_ready()
            || scope.generation != initial_scope_generation
            || !settings_editable.get_untracked()
            || settings_saving.get_untracked()
            || module_detail_loading.get_untracked()
            || settings_draft_scope.get_untracked()
                != Some((slug.clone(), tenant_module.clone(), schema.clone()))
        {
            set_form_state.set(FormState::with_form_error(
                "The settings snapshot or session changed. Refresh and try again.".to_string(),
            ));
            return;
        }
        let baseline = match validate_settings_snapshot(&schema, tenant_module.as_ref()) {
            Ok(object) => object,
            Err(err) => {
                set_form_state.set(FormState::with_form_error(err));
                return;
            }
        };
        // The CAS revision must belong to the settings snapshot, not a newer
        // independent registry read that could authorize overwriting stale data.
        let registry_revision = module_list
            .get_untracked()
            .into_iter()
            .find(|module| module.module_slug == slug)
            .map(|module| module.lifecycle_revision);
        let expected_revision =
            settings_expected_revision(tenant_module.as_ref(), registry_revision);
        let Some(expected_revision) = expected_revision else {
            set_form_state.set(FormState::with_form_error(
                "The module lifecycle revision is unavailable. Refresh and try again.".to_string(),
            ));
            return;
        };

        set_form_state.set(FormState::idle());
        set_success_message.set(None);
        let visible_schema =
            visible_settings_schema(&schema, &effective_settings_modules.get_untracked());
        let settings_payload = if schema_supports_generated_form(&visible_schema) {
            let initial_draft = match build_settings_form_draft(&schema, tenant_module.as_ref()) {
                Ok(draft) => draft,
                Err(err) => {
                    set_form_state.set(FormState::with_form_error(err));
                    return;
                }
            };
            let draft = module_settings_form_draft.get_untracked();
            if schema.iter().any(|field| {
                !visible_schema
                    .iter()
                    .any(|visible| visible.key == field.key)
                    && draft.get(&field.key) != initial_draft.get(&field.key)
            }) {
                set_form_state.set(FormState::with_form_error(
                    "An edited setting became unavailable. Discard the draft or re-enable its module.".to_string(),
                ));
                return;
            }
            match schema_settings_payload(&visible_schema, &draft, &initial_draft, baseline) {
                Ok(payload) => payload,
                Err(err) => {
                    set_form_state.set(FormState::with_form_error(err));
                    return;
                }
            }
        } else if visible_schema.len() == schema.len() {
            match parse_settings_object(&module_settings_draft.get_untracked()) {
                Ok(object) => serde_json::Value::Object(object).to_string(),
                Err(_) => {
                    set_form_state.set(FormState::with_form_error(
                        "Module settings must be a valid JSON object.".to_string(),
                    ));
                    return;
                }
            }
        } else {
            return;
        };
        // Keep the same UUID for the same exact settings payload and revision
        // until an owner receipt confirms the write. Never automatically replay.
        let identity = (
            "settings".to_string(),
            slug.clone(),
            expected_revision,
            settings_payload.clone(),
        );
        let Some(idempotency_key) =
            lifecycle_command_keys.try_update(|keys| retained_command_key(keys, identity.clone()))
        else {
            return;
        };
        let submitted_draft = StoredSettingsDraft {
            scope: (slug.clone(), tenant_module, schema),
            raw: module_settings_draft.get_untracked(),
            fields: module_settings_form_draft.get_untracked(),
        };
        let auth_for_response = auth_for_save.clone();
        tenant_reconciliation_required.set(true);
        set_settings_loading_slug.set(Some(slug.clone()));
        spawn_local(async move {
            if !refresh_scope_current(&token_val, &tenant_val) {
                return;
            }
            set_form_state.set(FormState::submitting());
            let result = transport::update_module_settings(
                slug.clone(),
                settings_payload,
                expected_revision,
                idempotency_key,
                token_val.clone(),
                tenant_val.clone(),
            )
            .await;
            let response_scope = auth_for_response.client_scope_untracked();
            let Some(selected_slug) = selected_module_slug.try_get_untracked() else {
                return;
            };
            if !response_scope.is_ready()
                || response_scope.generation != initial_scope_generation
                || !refresh_scope_current(&token_val, &tenant_val)
            {
                return;
            }
            let still_selected = selected_slug.as_deref() == Some(slug.as_str());
            match result {
                Ok(module) if module.module_slug != slug => {
                    if still_selected {
                        set_form_state.set(FormState::with_form_error(
                            "Settings response did not match the requested module.".to_string(),
                        ));
                    } else {
                        set_form_state.set(FormState::idle());
                    }
                }
                Ok(module)
                    if module.revision < expected_revision
                        || parse_settings_object(&module.settings).is_err()
                        || submitted_draft.scope.1.as_ref().is_some_and(|previous| {
                            previous.revision == module.revision && previous != &module
                        }) =>
                {
                    if still_selected {
                        set_form_state.set(FormState::with_form_error(
                            "Settings response conflicts with the submitted snapshot. Refresh the page.".to_string(),
                        ));
                    } else {
                        set_form_state.set(FormState::idle());
                    }
                }
                Ok(module) => {
                    lifecycle_command_keys.update(|keys| {
                        keys.remove(&identity);
                    });
                    acknowledged_lifecycle_revisions.update(|revisions| {
                        remember_lifecycle_receipt(revisions, &module.module_slug, module.revision);
                    });
                    let active_matches_submission = settings_draft_scope.get_untracked().as_ref()
                        == Some(&submitted_draft.scope)
                        && module_settings_draft.get_untracked() == submitted_draft.raw
                        && module_settings_form_draft.get_untracked() == submitted_draft.fields;
                    let superseded = tenant_module_list.get_untracked().iter().any(|existing| {
                        existing.module_slug == slug && existing.revision > module.revision
                    });
                    if !superseded {
                        set_settings_draft_cache.update(|drafts| {
                            clear_submitted_cached_draft(drafts, &submitted_draft);
                        });
                        // A selection may change before the switch effect archives
                        // the active draft. Do not archive a successfully saved one.
                        if !still_selected && active_matches_submission {
                            set_settings_draft_dirty.set(false);
                        }
                    }
                    if !superseded
                        && still_selected
                        && active_matches_submission
                        && current_settings_scope.get_untracked()
                            == Some(submitted_draft.scope.clone())
                    {
                        let schema = submitted_draft.scope.2.clone();
                        let next_draft =
                            build_settings_form_draft(&schema, Some(&module)).unwrap_or_default();
                        set_module_settings_form_draft.set(next_draft);
                        set_module_settings_draft.set(pretty_json(&module.settings));
                        set_settings_draft_dirty.set(false);
                        set_settings_draft_scope.set(Some((
                            slug.clone(),
                            Some(module.clone()),
                            schema,
                        )));
                    }
                    set_tenant_module_list.update(|modules: &mut Vec<TenantModule>| {
                        if let Some(existing) = modules
                            .iter_mut()
                            .find(|existing| existing.module_slug == module.module_slug)
                        {
                            if module.revision > existing.revision {
                                *existing = module.clone();
                            }
                        } else {
                            modules.push(module.clone());
                            modules.sort_by(|left, right| left.module_slug.cmp(&right.module_slug));
                        }
                    });
                    if still_selected {
                        set_success_message
                            .set(Some(format!("Saved tenant settings for {}", slug)));
                    }
                    set_form_state.set(FormState::idle());
                }
                Err(err) if still_selected => {
                    set_form_state.set(FormState::with_form_error(format!(
                        "Settings outcome not confirmed: {err}. Review the refreshed owner snapshot before submitting again."
                    )))
                }
                Err(_) => set_form_state.set(FormState::idle()),
            }
            refresh_orchestration_state(
                token_val,
                tenant_val,
                applied_catalog_filters.get_untracked(),
                true,
            );
            set_settings_loading_slug.set(None);
        });
    });
    let navigate_for_inspect = navigate.clone();
    let on_inspect = Callback::new(move |slug: String| {
        set_selected_module_detail.set(
            marketplace_catalog
                .get()
                .into_iter()
                .find(|module| module.slug == slug),
        );
        navigate_for_inspect(
            &format!("/modules?module_slug={}", slug),
            Default::default(),
        );
    });
    let navigate_for_close = navigate.clone();
    let on_close_detail = Callback::new(move |_| {
        navigate_for_close("/modules", Default::default());
    });
    let request_module_detail = Callback::new(move |slug: String| {
        let scope = auth_for_detail.client_scope_untracked();
        if !scope.is_ready() || scope.generation != initial_scope_generation {
            return;
        }
        let Some(request) = module_detail_request.get_untracked().checked_add(1) else {
            set_form_state.set(FormState::with_form_error(
                "Module detail refresh limit reached. Reload the page.".to_string(),
            ));
            return;
        };
        set_module_detail_request.set(request);
        let token_value = token.get_untracked();
        let tenant_value = tenant.get_untracked();
        let response_auth = auth_for_detail.clone();
        // Private lifecycle is valid only for a completed current detail
        // read. Keep catalog metadata, never retain a stale private snapshot
        // while refreshing or after a denied/failed request.
        set_selected_module_detail.update(|detail| {
            if let Some(detail) = detail.as_mut() {
                detail.registry_lifecycle = None;
            }
        });
        set_module_detail_loading.set(true);
        spawn_local(async move {
            let result =
                transport::fetch_marketplace_module(slug.clone(), token_value, tenant_value).await;
            let Some(selected_slug) = selected_module_slug.try_get_untracked() else {
                return;
            };
            let Some(current_request) = module_detail_request.try_get_untracked() else {
                return;
            };
            let scope = response_auth.client_scope_untracked();
            if !accepts_module_detail_response(
                &slug,
                selected_slug.as_deref(),
                request,
                current_request,
                scope.is_ready(),
                initial_scope_generation,
                scope.generation,
            ) {
                return;
            }
            match result {
                Ok(module) if module.as_ref().is_none_or(|module| module.slug == slug) => {
                    set_selected_module_detail.set(module);
                }
                Ok(_) => set_form_state.set(FormState::with_form_error(
                    "Module detail response did not match the requested module.".to_string(),
                )),
                Err(err) => set_form_state.set(FormState::with_form_error(format!("{}", err))),
            }
            set_module_detail_loading.set(false);
        });
    });
    let on_refresh_detail = Callback::new(move |_| {
        if let Some(slug) = selected_module_slug.get_untracked() {
            request_module_detail.run(slug);
        }
    });
    let on_apply_filters = Callback::new(move |_| {
        set_form_state.set(FormState::idle());
        let token_value = token.get();
        let tenant_value = tenant.get();
        let filters = catalog_filter_draft.get();
        set_applied_catalog_filters.set(filters.clone());
        refresh_marketplace_catalog(token_value, tenant_value, filters, false);
    });
    let on_reset_filters = Callback::new(move |_| {
        let defaults = CatalogFilters::default();
        set_catalog_filter_draft.set(defaults.clone());
        set_applied_catalog_filters.set(defaults.clone());
        set_form_state.set(FormState::idle());
        let token_value = token.get();
        let tenant_value = tenant.get();
        refresh_marketplace_catalog(token_value, tenant_value, defaults, false);
    });

    let core_modules = move || {
        let installed = installed_module_list.get();
        module_list
            .get()
            .into_iter()
            .filter(|module| {
                installed
                    .iter()
                    .find(|item| item.slug == module.module_slug)
                    .map_or_else(|| module.is_core(), |item| item.required)
            })
            .collect::<Vec<_>>()
    };
    let installed_optional_modules = move || {
        let installed = installed_module_list.get();
        module_list
            .get()
            .into_iter()
            .filter(|module| {
                installed
                    .iter()
                    .any(|item| item.slug == module.module_slug && !item.required)
            })
            .collect::<Vec<_>>()
    };
    let marketplace_modules = move || {
        let installed: HashSet<String> = installed_module_list
            .get()
            .into_iter()
            .map(|module| module.slug)
            .collect();
        marketplace_catalog
            .get()
            .into_iter()
            .filter(|module| !installed.contains(&module.slug))
            .collect::<Vec<_>>()
    };
    let catalog_for_slug = move |slug: &str| {
        marketplace_catalog
            .get()
            .into_iter()
            .find(|module| module.slug == slug)
    };
    Effect::new(move |_| {
        if let Some(slug) = selected_module_slug.get()
            && selected_module_detail
                .get_untracked()
                .as_ref()
                .is_none_or(|module| module.slug != slug)
            && let Some(module) = marketplace_catalog
                .get()
                .into_iter()
                .find(|module| module.slug == slug)
        {
            set_selected_module_detail.set(Some(module));
        }
    });
    Effect::new(move |_| {
        if let Some(slug) = selected_module_slug.get() {
            request_module_detail.run(slug);
        }
    });
    let update_candidates = move || {
        let installed = installed_module_list.get();
        marketplace_catalog
            .get()
            .into_iter()
            .filter_map(|module| {
                let installed_module = installed
                    .iter()
                    .find(|item| item.slug == module.slug)
                    .cloned()?;
                match installed_module.version.clone() {
                    Some(current_version) if current_version != module.latest_version => {
                        Some((module, installed_module))
                    }
                    _ => None,
                }
            })
            .collect::<Vec<_>>()
    };
    let visible_installed_count = move || core_modules().len() + installed_optional_modules().len();
    let latest_build = move || {
        active_build_state.get().or_else(|| {
            build_history_state
                .get()
                .and_then(|history| history.into_iter().next())
        })
    };

    let admin_surface_for_detail = StoredValue::new(admin_surface.clone());

    view! {
        <div class="space-y-8">
            <Show when=move || !active_build_confirmed.get()>
                <p role="status" class="text-sm text-muted-foreground">"Active build state is unconfirmed. Platform composition commands are disabled until the owner responds."</p>
            </Show>
            <CompositionDependencyDialog
                pending=pending_composition_change
                busy=platform_mutation_blocked
                on_confirm=confirm_dependency_preview
            />
            <div class="rounded-xl border border-border bg-card p-6 shadow-sm">
                <div class="space-y-2">
                    <h3 class="text-sm font-medium text-card-foreground">"Admin surface policy"</h3>
                    <p class="text-sm text-muted-foreground">
                        {if is_showcase_surface {
                            "Next admin is a showcase surface. Dedicated module UI appears only where a module is explicitly marked with Next showcase support."
                        } else {
                            "Leptos admin is the canonical operator surface for module UI and ongoing module parity."
                        }}
                    </p>
                </div>
                <div class="mt-4 flex flex-wrap items-center gap-2 text-xs">
                    <span class="inline-flex items-center rounded-full bg-secondary px-2.5 py-0.5 font-semibold text-secondary-foreground">
                        {if is_showcase_surface { "Current: Next showcase" } else { "Current: Leptos canonical" }}
                    </span>
                    <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 font-medium text-muted-foreground">
                        "Primary modules target Leptos first"
                    </span>
                </div>
            </div>

            <Show when=move || tenant_reconciliation_error.get().is_some()>
                <p role="alert" class="text-sm text-destructive">{move || tenant_reconciliation_error.get().unwrap_or_default()}</p>
            </Show>
            <Show when=move || form_state.get().form_error.is_some()>
                <div class="rounded-lg border border-destructive/50 bg-destructive/10 px-4 py-3 text-sm text-destructive">{move || form_state.get().form_error.unwrap_or_default()}</div>
            </Show>
            <Show when=move || success_message.get().is_some()>
                <UiSuccessMessage message=success_message.get().unwrap_or_default() />
            </Show>
            <div class="rounded-xl border border-border bg-card p-6 shadow-sm">
                <div class="flex flex-wrap items-start justify-between gap-3">
                    <div class="space-y-2">
                        <h3 class="text-base font-semibold text-card-foreground">"Lifecycle recovery"</h3>
                        <p class="text-sm text-muted-foreground">"Failed post-hook operations are recovered through the canonical GraphQL control-plane surface."</p>
                    </div>
                    <button
                        type="button"
                        class="inline-flex items-center justify-center rounded-md border border-border bg-background px-3 py-2 text-sm font-medium text-foreground transition-colors hover:bg-accent disabled:pointer-events-none disabled:opacity-50"
                        disabled=move || mutation_busy.get() || recovery_refreshing.get()
                        on:click=move |_| on_refresh_recovery_plans.run(())
                    >
                        {move || if recovery_refreshing.get() { "Refreshing..." } else { "Refresh recovery" }}
                    </button>
                </div>
                <div class="mt-4 space-y-3">
                    <Show
                        when=move || !failed_recovery_plans.get().is_empty()
                        fallback=move || view! {
                            <p role="status" class="text-sm text-muted-foreground">{move || if recovery_refreshing.get() {
                                "Loading lifecycle recovery plans..."
                            } else if recovery_confirmed.get() {
                                "No lifecycle recovery items."
                            } else {
                                "Lifecycle recovery plans are unavailable."
                            }}</p>
                        }
                    >
                        {move || failed_recovery_plans.get().into_iter().map(|plan| {
                            let operation_id = StoredValue::new(plan.operation_id.clone());
                            let operation_id_for_retry = operation_id;
                            let operation_id_for_compensate = operation_id;
                            let module_slug = plan.module_slug.clone();
                            let requested_state = if plan.requested_enabled { "enable" } else { "disable" };
                            let summary = recovery_plan_summary(&plan);
                            let status_label = humanize_label(&plan.status);
                            let action_label = recovery_plan_action_label(&plan);
                            let retryable = plan.retryable;
                            let compensatable = plan.retryable && plan.issue == "post_hook_failed";
                            let correlation_id = plan.correlation_id.clone();
                            let correlation_id_for_badge = correlation_id.clone();
                            view! {
                                <div class="rounded-lg border border-border px-3 py-3">
                                    <div class="flex flex-wrap items-start justify-between gap-3">
                                        <div class="space-y-1">
                                            <p class="text-sm font-medium text-card-foreground">{format!("{} / {}", module_slug, requested_state)}</p>
                                            <p class="text-xs text-muted-foreground">{summary}</p>
                                            <Show when=move || !retryable>
                                                <p class="text-xs text-muted-foreground">"Automatic recovery is unavailable until original hook identity and termination of external effects are verified. Lease expiry is not proof of quiescence."</p>
                                            </Show>
                                            <div class="flex flex-wrap items-center gap-2 text-xs">
                                                <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 font-medium text-muted-foreground">{status_label}</span>
                                                <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 font-medium text-muted-foreground">{action_label}</span>
                                                <Show when=move || correlation_id.is_some()>
                                                    <span class="inline-flex items-center rounded-full bg-secondary px-2.5 py-0.5 font-semibold text-secondary-foreground">{format!("corr {}", correlation_id_for_badge.clone().unwrap_or_default())}</span>
                                                </Show>
                                            </div>
                                        </div>
                                        <div class="flex flex-wrap items-center gap-2">
                                            <button
                                                type="button"
                                                class="inline-flex items-center justify-center rounded-md border border-border bg-background px-3 py-2 text-xs font-medium text-foreground transition-colors hover:bg-accent disabled:pointer-events-none disabled:opacity-50"
                                                disabled=move || mutation_blocked.get() || !recovery_confirmed.get() || !retryable
                                                on:click=move |_| on_retry_recovery.run(operation_id_for_retry.get_value())
                                            >
                                                "Retry"
                                            </button>
                                            <button
                                                type="button"
                                                class="inline-flex items-center justify-center rounded-md bg-primary px-3 py-2 text-xs font-medium text-primary-foreground transition-colors hover:bg-primary/90 disabled:pointer-events-none disabled:opacity-50"
                                                disabled=move || mutation_blocked.get() || !recovery_confirmed.get() || !compensatable
                                                on:click=move |_| on_compensate_recovery.run(operation_id_for_compensate.get_value())
                                            >
                                                "Compensate"
                                            </button>
                                        </div>
                                    </div>
                                </div>
                            }
                        }).collect_view()}
                    </Show>
                </div>
            </div>

            <div class="grid gap-4 xl:grid-cols-[minmax(0,1.4fr)_repeat(3,minmax(0,0.8fr))]">
                <div class="rounded-xl border border-border bg-card p-6 shadow-sm xl:col-span-2">
                    <div class="space-y-2">
                        <h3 class="text-base font-semibold text-card-foreground">"Build orchestration"</h3>
                        <p class="text-sm text-muted-foreground">"Install, uninstall, and upgrade actions queue a shared rebuild for both admin stacks."</p>
                    </div>
                    <div class="mt-4">
                        <Show when=move || latest_build().is_some() fallback=move || view! { <p role="status" class="text-sm text-muted-foreground">{move || build_empty_message(active_build_confirmed.get(), build_history_state.get().is_some())}</p> }>
                            {move || latest_build().map(|build| {
                                let progress_value = build.progress.clamp(0, 100);
                                let is_candidate = is_candidate_build(&build);
                                view! {
                                    <div class="space-y-4">
                                        <div class="flex items-center justify-between gap-3">
                                            <div class="space-y-1">
                                                <div class="flex items-center gap-2">
                                                    <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 text-xs font-medium text-muted-foreground">{humanize_label(build.status.as_str())}</span>
                                                    <span class="text-xs text-muted-foreground">{humanize_label(build.stage.as_str())}</span>
                                                </div>
                                                <p class="text-sm font-medium text-card-foreground">{if build.modules_delta.is_empty() { build.reason.clone().unwrap_or_else(|| "Platform module rebuild".to_string()) } else { build.modules_delta.clone() }}</p>
                                                <p class="text-xs text-muted-foreground">{format!("Updated {}", build.updated_at)}</p>
                                            </div>
                                            <span class="text-sm font-semibold text-card-foreground">{format!("{}%", progress_value)}</span>
                                        </div>
                                        <Show when=move || is_candidate>
                                            <p class="text-xs text-muted-foreground">
                                                "Candidate build only. A successful build does not install, remove, or upgrade the module on the running platform."
                                            </p>
                                        </Show>
                                        <progress class="h-2 w-full overflow-hidden rounded-full accent-primary" max="100" value=progress_value></progress>
                                        <p class="text-xs text-muted-foreground">{move || if !active_build_confirmed.get() { "Active platform build is unavailable. The last returned history entry is shown for context." } else if active_build_state.get().is_some() { "Platform actions stay locked until the current build finishes." } else { "No active build. The latest history entry is shown for context." }}</p>
                                        <Show when=move || active_build_state.get().as_ref().is_some_and(is_build_active)>
                                            <p class="text-xs text-muted-foreground">
                                                "Live refresh is active every 5 seconds while this build is running."
                                            </p>
                                        </Show>
                                    </div>
                                }
                            })}
                        </Show>
                    </div>
                </div>
                <div class="rounded-xl border border-border bg-card p-6 shadow-sm"><h3 class="text-sm font-medium text-card-foreground">"Installed"</h3><p class="mt-3 text-3xl font-semibold text-card-foreground">{visible_installed_count}</p><p class="mt-2 text-xs text-muted-foreground">"Core and optional modules visible to this admin workspace."</p></div>
                <div class="rounded-xl border border-border bg-card p-6 shadow-sm"><h3 class="text-sm font-medium text-card-foreground">"Marketplace"</h3><p class="mt-3 text-3xl font-semibold text-card-foreground">{move || marketplace_modules().len()}</p><p class="mt-2 text-xs text-muted-foreground">"Optional modules available to add into modules.toml."</p></div>
                <div class="rounded-xl border border-border bg-card p-6 shadow-sm"><h3 class="text-sm font-medium text-card-foreground">"Updates"</h3><p class="mt-3 text-3xl font-semibold text-card-foreground">{move || update_candidates().len()}</p><p class="mt-2 text-xs text-muted-foreground">"Version-pinned modules that can be upgraded from this screen."</p></div>
            </div>
            <div class="rounded-xl border border-border bg-card p-6 shadow-sm">
                <div class="space-y-2">
                    <h3 class="text-base font-semibold text-card-foreground">"Catalog filters"</h3>
                    <p class="text-sm text-muted-foreground">
                        "Narrow Marketplace and Updates to the modules you actually want to review."
                    </p>
                </div>
                <div class="mt-4 grid gap-3 lg:grid-cols-[minmax(0,2fr)_repeat(4,minmax(0,1fr))_auto_auto]">
                    <input
                        class="h-9 rounded-md border border-input bg-background px-3 text-sm text-foreground shadow-xs outline-none transition focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/40"
                        prop:value=move || catalog_filter_draft.get().search
                        placeholder="Search by name, slug, or description"
                        on:input=move |event| {
                            let value = event_target_value(&event);
                            set_catalog_filter_draft.update(|filters| filters.search = value);
                        }
                    />
                    <select
                        class="h-9 rounded-md border border-input bg-background px-3 text-sm text-foreground shadow-xs outline-none transition focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/40"
                        prop:value=move || catalog_filter_draft.get().category
                        on:change=move |event| {
                            let value = event_target_value(&event);
                            set_catalog_filter_draft.update(|filters| filters.category = value);
                        }
                    >
                        <option value="all">"All categories"</option>
                        {move || known_categories.get().into_iter().map(|category| {
                            view! {
                                <option value=category.clone()>{humanize_label(&category)}</option>
                            }
                        }).collect_view()}
                    </select>
                    <select
                        class="h-9 rounded-md border border-input bg-background px-3 text-sm text-foreground shadow-xs outline-none transition focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/40"
                        prop:value=move || catalog_filter_draft.get().tag
                        on:change=move |event| {
                            let value = event_target_value(&event);
                            set_catalog_filter_draft.update(|filters| filters.tag = value);
                        }
                    >
                        <option value="all">"All tags"</option>
                        {move || known_tags.get().into_iter().map(|tag| {
                            view! {
                                <option value=tag.clone()>{humanize_label(&tag)}</option>
                            }
                        }).collect_view()}
                    </select>
                    <select
                        class="h-9 rounded-md border border-input bg-background px-3 text-sm text-foreground shadow-xs outline-none transition focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/40"
                        prop:value=move || catalog_filter_draft.get().source
                        on:change=move |event| {
                            let value = event_target_value(&event);
                            set_catalog_filter_draft.update(|filters| filters.source = value);
                        }
                    >
                        <option value="all">"All sources"</option>
                        {move || known_sources.get().into_iter().map(|source| {
                            view! {
                                <option value=source.clone()>{humanize_label(&source)}</option>
                            }
                        }).collect_view()}
                    </select>
                    <select
                        class="h-9 rounded-md border border-input bg-background px-3 text-sm text-foreground shadow-xs outline-none transition focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/40"
                        prop:value=move || catalog_filter_draft.get().trust_level
                        on:change=move |event| {
                            let value = event_target_value(&event);
                            set_catalog_filter_draft.update(|filters| filters.trust_level = value);
                        }
                    >
                        <option value="all">"All trust levels"</option>
                        <option value="core">"Core"</option>
                        <option value="verified">"Verified"</option>
                        <option value="unverified">"Unverified"</option>
                        <option value="private">"Private"</option>
                    </select>
                    <button
                        type="button"
                        class=move || {
                            if catalog_filter_draft.get().only_compatible {
                                "inline-flex items-center justify-center rounded-md bg-primary px-3 py-2 text-sm font-medium text-primary-foreground transition-colors hover:bg-primary/90"
                            } else {
                                "inline-flex items-center justify-center rounded-md border border-border bg-background px-3 py-2 text-sm font-medium text-foreground transition-colors hover:bg-accent"
                            }
                        }
                        on:click=move |_| {
                            set_catalog_filter_draft.update(|filters| {
                                filters.only_compatible = !filters.only_compatible;
                            });
                        }
                    >
                        {move || if catalog_filter_draft.get().only_compatible {
                            "Compatible only"
                        } else {
                            "Include risks"
                        }}
                    </button>
                    <button
                        type="button"
                        class=move || {
                            if catalog_filter_draft.get().installed_only {
                                "inline-flex items-center justify-center rounded-md bg-primary px-3 py-2 text-sm font-medium text-primary-foreground transition-colors hover:bg-primary/90"
                            } else {
                                "inline-flex items-center justify-center rounded-md border border-border bg-background px-3 py-2 text-sm font-medium text-foreground transition-colors hover:bg-accent"
                            }
                        }
                        on:click=move |_| {
                            set_catalog_filter_draft.update(|filters| {
                                filters.installed_only = !filters.installed_only;
                            });
                        }
                    >
                        {move || if catalog_filter_draft.get().installed_only {
                            "Installed only"
                        } else {
                            "All install states"
                        }}
                    </button>
                </div>
                <div class="mt-4 flex flex-wrap items-center justify-between gap-3">
                    <div class="flex flex-wrap items-center gap-2 text-xs">
                        <span class="inline-flex items-center rounded-full bg-secondary px-2.5 py-0.5 font-semibold text-secondary-foreground">
                            {move || if catalog_refreshing.get() { "Refreshing catalog" } else { "Catalog ready" }}
                        </span>
                        <Show when=move || catalog_filter_draft.get() != applied_catalog_filters.get()>
                            <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 font-medium text-muted-foreground">
                                "Pending changes"
                            </span>
                        </Show>
                        <Show when=move || !applied_catalog_filters.get().search.is_empty()>
                            <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 font-medium text-muted-foreground">
                                {move || format!("Search: {}", applied_catalog_filters.get().search)}
                            </span>
                        </Show>
                        <Show when=move || applied_catalog_filters.get().category != "all">
                            <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 font-medium text-muted-foreground">
                                {move || format!("Category: {}", humanize_label(&applied_catalog_filters.get().category))}
                            </span>
                        </Show>
                        <Show when=move || applied_catalog_filters.get().tag != "all">
                            <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 font-medium text-muted-foreground">
                                {move || format!("Tag: {}", humanize_label(&applied_catalog_filters.get().tag))}
                            </span>
                        </Show>
                        <Show when=move || applied_catalog_filters.get().source != "all">
                            <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 font-medium text-muted-foreground">
                                {move || format!("Source: {}", humanize_label(&applied_catalog_filters.get().source))}
                            </span>
                        </Show>
                        <Show when=move || applied_catalog_filters.get().trust_level != "all">
                            <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 font-medium text-muted-foreground">
                                {move || format!("Trust: {}", humanize_label(&applied_catalog_filters.get().trust_level))}
                            </span>
                        </Show>
                        <Show when=move || applied_catalog_filters.get().only_compatible>
                            <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 font-medium text-muted-foreground">
                                "Compatible only"
                            </span>
                        </Show>
                        <Show when=move || applied_catalog_filters.get().installed_only>
                            <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 font-medium text-muted-foreground">
                                "Installed only"
                            </span>
                        </Show>
                    </div>
                    <div class="flex items-center gap-2">
                        <button
                            type="button"
                            class="inline-flex items-center justify-center rounded-md border border-border bg-background px-3 py-2 text-sm font-medium text-foreground transition-colors hover:bg-accent disabled:pointer-events-none disabled:opacity-50"
                            disabled=move || catalog_refreshing.get()
                            on:click=move |_| on_reset_filters.run(())
                        >
                            "Reset"
                        </button>
                        <button
                            type="button"
                            class="inline-flex items-center justify-center rounded-md bg-primary px-3 py-2 text-sm font-medium text-primary-foreground transition-colors hover:bg-primary/90 disabled:pointer-events-none disabled:opacity-50"
                            disabled=move || catalog_refreshing.get()
                            on:click=move |_| on_apply_filters.run(())
                        >
                            {move || if catalog_refreshing.get() { "Refreshing..." } else { "Apply filters" }}
                        </button>
                    </div>
                </div>
            </div>
            <Show when=move || selected_module_slug.get().is_some()>
                {move || {
                    let admin_surface_value = admin_surface_for_detail.get_value();
                    selected_module_slug.get().map(|slug| {
                        let detail_panel_input = ModuleDetailPanelInput {
                            admin_surface: admin_surface_value.clone(),
                            selected_slug: slug,
                            module: selected_module_detail.get().filter(|module| module.slug == selected_module_slug.get().unwrap_or_default()),
                            tenant_module: selected_tenant_module.get(),
                            settings_schema: settings_display_schema.get(),
                            settings_hide_raw,
                            settings_form_supported,
                            settings_form_draft: Signal::derive(move || {
                                module_settings_form_draft.get()
                            }),
                            settings_draft: Signal::derive(move || module_settings_draft.get()),
                            settings_editable,
                            settings_snapshot_invalid,
                            settings_draft_conflict,
                            settings_saving,
                            loading: Signal::derive(move || module_detail_loading.get()),
                            access_token: Signal::derive(move || token.get()),
                            tenant_slug: Signal::derive(move || tenant.get()),
                            on_settings_field_input,
                            on_settings_input,
                            on_discard_settings_draft,
                            on_save_settings,
                            on_refresh_detail,
                            on_close: on_close_detail,
                        };
                        view! {
                            <ModuleDetailPanel input=detail_panel_input />
                        }
                    })
                }}
            </Show>
            <div class="space-y-6">
                <div class="inline-flex w-fit items-center rounded-lg bg-muted p-1">
                    <button type="button" class=move || tab_button_class(selected_tab.get() == ModulesTab::Installed) on:click=move |_| set_selected_tab.set(ModulesTab::Installed)>"Installed"</button>
                    <button type="button" class=move || tab_button_class(selected_tab.get() == ModulesTab::Marketplace) on:click=move |_| set_selected_tab.set(ModulesTab::Marketplace)>"Marketplace"</button>
                    <button type="button" class=move || tab_button_class(selected_tab.get() == ModulesTab::Updates) on:click=move |_| set_selected_tab.set(ModulesTab::Updates)>"Updates"</button>
                </div>                <Show when=move || selected_tab.get() == ModulesTab::Installed>
                    <div class="space-y-6">
                        <div class="rounded-xl border border-border bg-card p-6 shadow-sm">
                            <div class="space-y-2"><h3 class="text-base font-semibold text-card-foreground">"Build history"</h3><p class="text-sm text-muted-foreground">"Recent rebuild jobs requiring host-global read authority."</p></div>
                            <div class="mt-4 space-y-3">
                                <Show when=move || build_history_state.get().is_some_and(|history| !history.is_empty()) fallback=move || view! { <p role="status" class="text-sm text-muted-foreground">{move || if build_history_state.get().is_some() { "No builds yet." } else { "Build history is unavailable." }}</p> }>
                                    {move || build_history_state.get().into_iter().flatten().map(|build| {
                                        let primary = if build.modules_delta.is_empty() { build.reason.clone().unwrap_or_else(|| build.id.clone()) } else { build.modules_delta.clone() };
                                        let logs_url = build.logs_url.clone();
                                        let logs_url_for_when = logs_url.clone();
                                        let error_message = build.error_message.clone();
                                        let error_message_for_when = error_message.clone();
                                        view! {
                                            <div class="flex items-center justify-between gap-3 rounded-lg border border-border px-3 py-2">
                                                <div class="space-y-1">
                                                    <p class="text-sm font-medium text-card-foreground">{primary}</p>
                                                    <p class="text-xs text-muted-foreground">{format!("{} / {} / {}%", humanize_label(build.status.as_str()), humanize_label(build.stage.as_str()), build.progress)}</p>
                                                    <Show when=move || error_message_for_when.is_some()>
                                                        <p class="text-xs text-destructive">{error_message.clone().unwrap_or_default()}</p>
                                                    </Show>
                                                    <div class="flex flex-wrap items-center gap-2 text-xs">
                                                        <Show when=move || logs_url_for_when.is_some()>
                                                            <a class="text-primary underline-offset-4 hover:underline" href=logs_url.clone().unwrap_or_default() target="_blank" rel="noreferrer">
                                                                "Open logs"
                                                            </a>
                                                        </Show>
                                                    </div>
                                                </div>
                                                <div class="space-y-2 text-right">
                                                    <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 text-xs font-medium text-muted-foreground">{humanize_label(build.status.as_str())}</span>
                                                    <p class="text-xs text-muted-foreground">{build.created_at.clone()}</p>
                                                </div>
                                            </div>
                                        }
                                    }).collect_view()}
                                </Show>
                            </div>
                        </div>
                        <div class="space-y-3">
                            <div class="flex items-center gap-2"><Icon name=IconName::Shield class="h-5 w-5 text-muted-foreground" /><h3 class="text-lg font-semibold text-foreground">{i18n.translate("modules.section.core")}</h3><span class="inline-flex items-center rounded-full bg-secondary px-2.5 py-0.5 text-xs font-semibold text-secondary-foreground">{i18n.translate("modules.always_active")}</span></div>
                            <div class="grid gap-4 md:grid-cols-2 xl:grid-cols-3">
                                {move || core_modules().into_iter().map(|module| {
                                    let slug = module.module_slug.clone();
                                    let slug_for_loading = slug.clone();
                                    let slug_for_version = slug.clone();
                                    let slug_for_catalog = slug_for_version.clone();
                                    let recommended = module.version.clone();
                                    let tenant_loading = Signal::derive(move || loading_slug.get().as_deref() == Some(&slug_for_loading));
                                    let platform_loading = Signal::derive(move || platform_loading_slug.get().as_deref() == Some(&slug));
                                    let platform_version = Signal::derive(move || installed_module_list.get().iter().find(|item| item.slug == slug_for_version).and_then(|item| item.version.clone()));
                                    let recommended_version = Signal::derive(move || Some(recommended.clone()));
                                    let catalog_module = catalog_for_slug(&slug_for_catalog);
                                    view! { <ModuleCard module=module system_module=true catalog_module=catalog_module tenant_loading=tenant_loading workspace_busy=mutation_blocked platform_loading=platform_loading platform_installed=Signal::derive(|| true) platform_busy=platform_mutation_blocked platform_version=platform_version recommended_version=recommended_version on_inspect=Some(on_inspect) /> }
                                }).collect_view()}
                            </div>
                        </div>
                        <div class="space-y-3">
                            <div class="flex items-center gap-2"><Icon name=IconName::Package class="h-5 w-5 text-muted-foreground" /><h3 class="text-lg font-semibold text-foreground">{i18n.translate("modules.section.optional")}</h3><span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 text-xs font-medium text-muted-foreground">{move || format!("{} installed", installed_optional_modules().len())}</span></div>
                            <Show when=move || !installed_optional_modules().is_empty() fallback=move || view! { <div class="rounded-xl border border-border bg-card p-6 shadow-sm"><p class="text-sm text-muted-foreground">"No optional modules are installed yet. Use the Marketplace tab to queue the first install."</p></div> }>
                                <div class="grid gap-4 md:grid-cols-2 xl:grid-cols-3">
                                    {move || installed_optional_modules().into_iter().map(|module| {
                                        let slug = module.module_slug.clone();
                                        let slug_for_loading = slug.clone();
                                        let slug_for_installed = slug.clone();
                                        let slug_for_version = slug.clone();
                                        let slug_for_catalog = slug_for_version.clone();
                                        let recommended = module.version.clone();
                                        let tenant_loading = Signal::derive(move || loading_slug.get().as_deref() == Some(&slug_for_loading));
                                        let platform_loading = Signal::derive(move || platform_loading_slug.get().as_deref() == Some(&slug));
                                        let platform_installed = Signal::derive(move || installed_module_list.get().iter().any(|item| item.slug == slug_for_installed));
                                        let platform_version = Signal::derive(move || installed_module_list.get().iter().find(|item| item.slug == slug_for_version).and_then(|item| item.version.clone()));
                                        let recommended_version = Signal::derive(move || Some(recommended.clone()));
                                        let catalog_module = catalog_for_slug(&slug_for_catalog);
                                        view! { <ModuleCard module=module catalog_module=catalog_module tenant_loading=tenant_loading workspace_busy=tenant_toggle_blocked platform_loading=platform_loading platform_installed=platform_installed platform_busy=platform_mutation_blocked platform_version=platform_version recommended_version=recommended_version on_toggle=Some(on_toggle) on_inspect=Some(on_inspect) on_uninstall=Some(on_uninstall) /> }
                                    }).collect_view()}
                                </div>
                            </Show>
                        </div>
                    </div>
                </Show>
                <ArtifactAdmissionPanel catalog=Signal::derive(marketplace_modules) visible=Signal::derive(move || selected_tab.get() == ModulesTab::Marketplace) blocked=mutation_busy confirm_busy=admission_busy on_settled=on_admission_settled />
                <ArtifactInventoryPanel visible=Signal::derive(move || selected_tab.get() == ModulesTab::Marketplace) blocked=mutation_busy confirm_busy=admission_busy on_settled=on_admission_settled refresh_epoch=artifact_inventory_epoch />
                <Show when=move || selected_tab.get() == ModulesTab::Marketplace>
                    <div class="space-y-6">
                        <div class="rounded-xl border border-border bg-card p-6 shadow-sm"><div class="space-y-2"><h3 class="text-base font-semibold text-card-foreground">"Catalog workspace"</h3><p class="text-sm text-muted-foreground">"Modules here are known to the platform registry but not yet present in modules.toml."</p></div></div>
                        <Show when=move || !registry_freshness.get().is_empty()>
                            <div class="rounded-xl border border-border bg-card p-6 shadow-sm">
                                <div class="space-y-2">
                                    <h3 class="text-base font-semibold text-card-foreground">"Federated registry freshness"</h3>
                                    <p class="text-sm text-muted-foreground">"Current status and last successful catalog access for every configured registry."</p>
                                </div>
                                <div class="mt-4 grid gap-3 md:grid-cols-2 xl:grid-cols-3">
                                    {move || registry_freshness.get().into_iter().map(|registry| {
                                        let status = registry.status;
                                        view! {
                                            <div class="rounded-lg border border-border p-4">
                                                <div class="flex items-center justify-between gap-3">
                                                    <p class="font-mono text-sm font-medium text-card-foreground">{registry.registry_id}</p>
                                                    <span class=format!("inline-flex items-center rounded-full px-2.5 py-0.5 text-xs font-semibold {}", registry_status_class(status))>{registry_status_label(status)}</span>
                                                </div>
                                                <dl class="mt-3 space-y-2 text-xs text-muted-foreground">
                                                    <div class="flex items-center justify-between gap-3"><dt>"Last success"</dt><dd class="font-mono text-card-foreground">{format_registry_last_success(registry.last_success_unix_ms)}</dd></div>
                                                    <div class="flex items-center justify-between gap-3"><dt>"Consecutive failures"</dt><dd class="font-mono text-card-foreground">{registry.consecutive_failures}</dd></div>
                                                </dl>
                                            </div>
                                        }
                                    }).collect_view()}
                                </div>
                            </div>
                        </Show>
                        <Show when=move || !marketplace_modules().is_empty() fallback=move || view! { <div class="rounded-xl border border-border bg-card p-6 shadow-sm"><p class="text-sm text-muted-foreground">"All optional registry modules are already installed in the platform manifest."</p></div> }>
                            <div class="grid gap-4 md:grid-cols-2 xl:grid-cols-3">
                                {move || marketplace_modules().into_iter().map(|module| {
                                    let module_info = catalog_entry_to_module_info(&module);
                                    let slug = module.slug.clone();
                                    let slug_for_loading = slug.clone();
                                    let recommended = module.latest_version.clone();
                                    let tenant_loading = Signal::derive(move || loading_slug.get().as_deref() == Some(&slug_for_loading));
                                    let platform_loading = Signal::derive(move || platform_loading_slug.get().as_deref() == Some(&slug));
                                    let recommended_version = Signal::derive(move || Some(recommended.clone()));
                                    view! { <ModuleCard module=module_info catalog_module=Some(module.clone()) tenant_loading=tenant_loading workspace_busy=mutation_blocked platform_loading=platform_loading platform_installed=Signal::derive(|| false) platform_busy=platform_mutation_blocked platform_version=Signal::derive(|| None) recommended_version=recommended_version on_install=Some(on_install) on_inspect=Some(on_inspect) /> }
                                }).collect_view()}
                            </div>
                        </Show>
                    </div>
                </Show>
                <Show when=move || selected_tab.get() == ModulesTab::Updates>
                    <div class="space-y-6">
                        <div class="rounded-xl border border-border bg-card p-6 shadow-sm"><div class="space-y-2"><h3 class="text-base font-semibold text-card-foreground">"Versioned updates"</h3><p class="text-sm text-muted-foreground">"Only modules with an explicit installed version and a newer registry version appear here."</p></div></div>

                        <button type="button" class="rounded-md border border-border px-3 py-2 text-sm disabled:opacity-50"
                            disabled=move || transition_command_busy.get() || transition_read_pending.get()
                            on:click=move |_| refresh_transition_state()>
                            "Refresh transitions"
                        </button>
                        {move || transition_scope_visible.get().then(|| transition_action_error.get()).flatten().map(|message| view! {
                            <p role="alert" class="text-destructive text-sm">{message}</p>
                        })}
                        {move || (transition_scope_visible.get()).then(|| transition_error.get()).flatten().map(|message| view! {
                            <div role="alert" class="text-destructive text-sm">{message}</div>
                        })}
                        {move || (retention_scope_visible.get()).then(|| retention_error.get()).flatten().map(|message| view! {
                            <div role="alert" class="text-destructive text-sm">{message}</div>
                        })}
                        {move || {
                            let transitions = if transition_scope_visible.get() {
                                active_transitions.get()
                            } else {
                                Vec::new()
                            };
                            transitions.into_iter().map(|checkpoint| {
                                view! {
                                    <TransitionControlCard
                                        checkpoint=checkpoint
                                        retention_holds=if retention_scope_visible.get() { retention_holds.get() } else { Vec::new() }
                                        retention_holds_available=retention_scope_visible.get() && retention_error.get().is_none()
                                        is_busy=transition_action_blocked
                                        on_action=on_transition_action
                                    />
                                }
                            }).collect_view()
                        }}

                        {move || if transition_scope_visible.get() && retention_scope_visible.get() && active_transitions.get().is_empty() && !retention_holds.get().is_empty() {
                            Some(view! {
                                <div class="rounded-xl border border-border bg-card p-6 shadow-sm">
                                    <h4 class="text-xs font-semibold uppercase tracking-wider text-muted-foreground mb-3">
                                        "Platform Artifact Retention Holds (" {move || retention_holds.get().len()} ")"
                                    </h4>
                                    <div class="space-y-1.5 font-mono text-xs">
                                        {move || retention_holds.get().into_iter().map(|hold| {
                                            view! {
                                                <div class="flex items-center justify-between border-b border-border/30 pb-1">
                                                    <span class="text-foreground">{hold.target_type} ": " {hold.target_identity}</span>
                                                    <span class="rounded bg-secondary px-2 py-0.5 text-secondary-foreground">{hold.kind}</span>
                                                </div>
                                            }
                                        }).collect_view()}
                                    </div>
                                </div>
                            })
                        } else {
                            None
                        }}

                        <Show when=move || !update_candidates().is_empty() fallback=move || view! { <div class="rounded-xl border border-border bg-card p-6 shadow-sm"><p class="text-sm font-medium text-card-foreground">"No pinned module updates detected."</p><p class="mt-2 text-sm text-muted-foreground">"Path-based local modules follow the current repository state and therefore do not show a separate version upgrade action."</p></div> }>
                            <div class="grid gap-4 md:grid-cols-2 xl:grid-cols-3">
                                {move || update_candidates().into_iter().map(|(module, installed_module)| {
                                    let slug = module.slug.clone();
                                    let platform_loading = Signal::derive(move || platform_loading_slug.get().as_deref() == Some(&slug));
                                    view! { <ModuleUpdateCard module=module installed_module=installed_module platform_loading=platform_loading platform_busy=platform_mutation_blocked on_inspect=on_inspect on_upgrade=on_upgrade /> }
                                }).collect_view()}
                            </div>
                        </Show>
                    </div>
                </Show>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_keys_only_change_after_confirmation_or_changed_input() {
        let mut keys = HashMap::new();
        let signature = ("install", "forum", 7, "1.0.0");
        let first = retained_command_key(&mut keys, signature);
        assert_eq!(retained_command_key(&mut keys, signature), first);
        assert_ne!(
            retained_command_key(&mut keys, ("install", "forum", 8, "1.0.0")),
            first
        );
        assert_ne!(
            retained_command_key(&mut keys, ("upgrade", "forum", 7, "1.0.0")),
            first
        );
        keys.remove(&signature);
        assert_ne!(retained_command_key(&mut keys, signature), first);
    }

    #[test]
    fn selected_transition_does_not_replace_a_newer_active_observation() {
        use rustok_api::ModuleTransitionStateView;
        let checkpoint = ModuleTransitionCheckpointView {
            operation_id: "operation".into(),
            revision: 7,
            module_slug: "forum".into(),
            tenant_id: None,
            predecessor_digest: Some("old".into()),
            candidate_digest: "new".into(),
            state: ModuleTransitionStateView::Observing,
            state_details: None,
            security_epoch: 1,
            recovery_attempt_count: 0,
            created_at: String::new(),
            updated_at: String::new(),
        };
        let mut newer = checkpoint.clone();
        newer.revision = 8;
        newer.state = ModuleTransitionStateView::Converged;
        let mut active = vec![newer.clone()];
        merge_selected_transition(&mut active, checkpoint.clone());
        assert_eq!(active, vec![newer.clone()]);
        let mut active = vec![checkpoint];
        merge_selected_transition(&mut active, newer.clone());
        assert_eq!(active, vec![newer.clone()]);
        assert!(!transition_action_available(
            &newer,
            &TransitionAction::Finalize
        ));
        assert!(!transition_action_available(
            &newer,
            &TransitionAction::Rollback("reason".into())
        ));
    }

    #[test]
    fn transition_replay_identity_matches_the_owner_command() {
        let op = "operation".to_string();
        assert_ne!(
            transition_command_identity(op.clone(), 7, TransitionAction::Finalize),
            transition_command_identity(op.clone(), 8, TransitionAction::Finalize)
        );
        assert_ne!(
            transition_command_identity(op.clone(), 7, TransitionAction::Rollback("reason".into())),
            transition_command_identity(op.clone(), 8, TransitionAction::Rollback("reason".into()))
        );
        assert_ne!(
            transition_command_identity(op.clone(), 7, TransitionAction::Rollback("reason".into())),
            transition_command_identity(op, 7, TransitionAction::Rollback("changed".into()))
        );
    }

    #[test]
    fn recovery_replays_keep_the_original_revision_and_key_per_action() {
        let mut commands = RecoveryCommands::new();
        let retry = ("operation".to_string(), RecoveryCommandKind::Retry);
        let compensate = ("operation".to_string(), RecoveryCommandKind::Compensate);
        let first = retained_recovery_command(&mut commands, retry.clone(), 7);
        assert_eq!(
            retained_recovery_command(&mut commands, retry.clone(), 9),
            first
        );
        let other = retained_recovery_command(&mut commands, compensate, 9);
        assert_eq!(other.0, 9);
        assert_ne!(other.1, first.1);
        commands.remove(&retry);
        let fresh = retained_recovery_command(&mut commands, retry, 10);
        assert_eq!(fresh.0, 10);
        assert_ne!(fresh.1, first.1);
    }

    #[test]
    fn workspace_mutations_require_a_current_idle_scope() {
        assert!(admits_workspace_mutation(true, false, false));
        assert!(!admits_workspace_mutation(false, false, false));
        assert!(!admits_workspace_mutation(true, true, false));
        assert!(!admits_workspace_mutation(true, false, true));
    }

    #[test]
    fn refresh_publication_requires_current_request_and_ready_auth_scope() {
        assert!(accepts_module_refresh_response(7, Some(7), true));
        assert!(!accepts_module_refresh_response(7, Some(8), true));
        assert!(!accepts_module_refresh_response(7, None, true));
        assert!(!accepts_module_refresh_response(7, Some(7), false));
    }

    fn numeric_field(key: &str, value_type: &str) -> ModuleSettingField {
        ModuleSettingField {
            key: key.to_string(),
            value_type: value_type.to_string(),
            required: false,
            default_value: None,
            description: None,
            min: None,
            max: None,
            options: Vec::new(),
            object_keys: Vec::new(),
            item_type: None,
            shape: None,
            required_modules: Vec::new(),
        }
    }

    #[test]
    fn settings_forms_keep_exact_nested_integers_on_edit() {
        let cases: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../../../../../crates/libs/rustok-settings/tests/fixtures/settings.json"
        ))
        .unwrap();
        let case = cases
            .iter()
            .find(|case| case["normalized"]["rules"].is_array())
            .unwrap();
        let field = numeric_field("rules", "array");
        let input = case["input"]["rules"].clone();
        let draft = HashMap::from([(
            "rules".into(),
            setting_field_draft_value(&field, Some(&input)),
        )]);
        let payload =
            schema_settings_payload(&[field], &draft, &HashMap::new(), serde_json::Map::new())
                .unwrap();
        assert_eq!(parse_settings_object(&payload).unwrap()["rules"], input);
        for raw in [
            "-9223372036854775809",
            "18446744073709551616",
            "1.5",
            "NaN",
            "Infinity",
        ] {
            assert!(parse_scalar_input_value(raw, "integer").is_none());
        }
    }

    #[test]
    fn settings_forms_preserve_integral_float_snapshots_and_reject_nested_overflow() {
        let field = numeric_field("limit", "integer");
        let source = tenant_settings(r#"{"limit":1.0,"other":18446744073709551615}"#);
        let baseline =
            validate_settings_snapshot(std::slice::from_ref(&field), Some(&source)).unwrap();
        let initial = HashMap::from([(
            "limit".into(),
            setting_field_draft_value(&field, baseline.get("limit")),
        )]);
        assert_eq!(initial["limit"], "1.0");
        let changed = HashMap::from([("limit".into(), "1e0".into())]);
        let payload = schema_settings_payload(&[field], &changed, &initial, baseline).unwrap();
        let parsed = parse_settings_object(&payload).unwrap();
        assert!(parsed["limit"].is_f64());
        assert_eq!(parsed["other"].as_u64(), Some(u64::MAX));
        for raw in [
            "-9223372036854775809",
            "1.00000000000000001",
            "9007199254740993.0",
        ] {
            assert!(parse_scalar_input_value(raw, "integer").is_none());
            let nested = format!(r#"[{{"limit":{raw}}}]"#);
            let draft = HashMap::from([("rules".into(), nested)]);
            assert!(
                schema_settings_payload(
                    &[numeric_field("rules", "array")],
                    &draft,
                    &HashMap::new(),
                    serde_json::Map::new()
                )
                .is_err()
            );
        }
    }

    #[test]
    fn settings_forms_preserve_large_integer_and_number_values() {
        let integer_field = numeric_field("integer", "integer");
        let number_field = numeric_field("number", "number");
        let integer = serde_json::json!(u64::MAX);
        let number = serde_json::json!(9_007_199_254_740_993_u64);
        let draft = HashMap::from([
            (
                integer_field.key.clone(),
                setting_field_draft_value(&integer_field, Some(&integer)),
            ),
            (
                number_field.key.clone(),
                setting_field_draft_value(&number_field, Some(&number)),
            ),
        ]);
        let payload = schema_settings_payload(
            &[integer_field, number_field],
            &draft,
            &HashMap::new(),
            serde_json::Map::new(),
        )
        .unwrap();
        let decoded: serde_json::Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(decoded["integer"], integer);
        assert_eq!(decoded["number"], number);
        assert_eq!(
            super::super::detail::json_editor::setting_option_draft_value("number", &number),
            "9007199254740993"
        );
        assert_eq!(
            parse_scalar_input_value("18446744073709551615", "number"),
            Some(integer)
        );
        assert_eq!(
            parse_scalar_input_value("18446744073709551616", "number"),
            None
        );
        assert_eq!(parse_scalar_input_value("NaN", "number"), None);
        assert_eq!(
            parse_scalar_input_value("1.5", "number"),
            Some(serde_json::json!(1.5))
        );
    }

    fn tenant_settings(settings: &str) -> TenantModule {
        TenantModule {
            module_slug: "example".to_string(),
            enabled: true,
            settings: settings.to_string(),
            revision: 7,
        }
    }

    #[test]
    fn settings_snapshot_rejects_invalid_objects_and_incompatible_fields() {
        let field = numeric_field("limit", "integer");
        for invalid in [
            "",
            "null",
            "[]",
            "{",
            "{\"limit\":\"3\"}",
            "{\"limit\":1.5}",
            "{\"limit\":-9223372036854775809}",
        ] {
            assert!(
                validate_settings_snapshot(
                    std::slice::from_ref(&field),
                    Some(&tenant_settings(invalid))
                )
                .is_err(),
                "{invalid}"
            );
        }
        let mut constrained = field.clone();
        constrained.options = vec![serde_json::json!(1), serde_json::json!(2)];
        assert!(
            validate_settings_snapshot(&[constrained], Some(&tenant_settings("{\"limit\":3}")))
                .is_err()
        );
        assert!(validate_settings_snapshot(&[field], None).is_ok());
    }

    #[test]
    fn settings_drafts_survive_switch_and_keep_their_original_snapshot() {
        let scope = (
            "forum".to_string(),
            Some(tenant_settings("{\"limit\":1}")),
            vec![],
        );
        let draft = StoredSettingsDraft {
            scope: scope.clone(),
            raw: "{\"limit\":-}".to_string(),
            fields: HashMap::from([("limit".to_string(), "-".to_string())]),
        };
        let mut cache = HashMap::new();
        assert_eq!(
            switch_cached_settings_draft(&mut cache, Some(draft.clone()), Some("blog")),
            None
        );
        assert_eq!(cache.get("forum"), Some(&draft));
        let restored = switch_cached_settings_draft(&mut cache, None, Some("forum")).unwrap();
        assert_eq!(restored, draft);
        assert!(cache.is_empty());
        let changed = (
            "forum".to_string(),
            Some(tenant_settings("{\"limit\":2}")),
            vec![],
        );
        assert!(!should_reset_settings_draft(
            Some(&restored.scope),
            Some(&changed),
            true
        ));
        assert_ne!(restored.scope, changed);
        assert_eq!(
            switch_cached_settings_draft(&mut cache, Some(restored.clone()), None),
            None
        );
        assert_eq!(
            switch_cached_settings_draft(&mut cache, None, Some("forum")),
            Some(restored)
        );
    }

    #[test]
    fn successful_response_only_clears_exact_submitted_cached_draft() {
        let mut cache = HashMap::new();
        let draft = StoredSettingsDraft {
            scope: ("forum".to_string(), Some(tenant_settings("{}")), vec![]),
            raw: "{}".to_string(),
            fields: HashMap::from([("limit".to_string(), "1".to_string())]),
        };
        cache.insert("forum".to_string(), draft.clone());
        let mut newer = draft.clone();
        newer.fields.insert("limit".to_string(), "2".to_string());
        cache.insert("forum".to_string(), newer.clone());
        clear_submitted_cached_draft(&mut cache, &draft);
        assert_eq!(cache.get("forum"), Some(&newer));
        clear_submitted_cached_draft(&mut cache, &newer);
        assert!(cache.is_empty());
    }

    #[test]
    fn detail_results_require_current_request_slug_and_auth_scope() {
        assert!(accepts_module_detail_response(
            "forum",
            Some("forum"),
            2,
            2,
            true,
            8,
            8
        ));
        assert!(!accepts_module_detail_response(
            "forum",
            Some("blog"),
            2,
            2,
            true,
            8,
            8
        ));
        assert!(!accepts_module_detail_response(
            "forum",
            Some("forum"),
            1,
            2,
            true,
            8,
            8
        ));
        assert!(!accepts_module_detail_response(
            "forum",
            Some("forum"),
            2,
            2,
            false,
            8,
            8
        ));
        assert!(!accepts_module_detail_response(
            "forum",
            Some("forum"),
            2,
            2,
            true,
            8,
            9
        ));
        assert!(!accepts_module_detail_response(
            "forum", None, 2, 2, true, 8, 8
        ));
    }

    #[test]
    fn settings_draft_is_not_reset_by_same_scope_or_same_module_changes() {
        let old = (
            "forum".to_string(),
            Some(tenant_settings("{\"limit\":1}")),
            vec![],
        );
        let changed = (
            "forum".to_string(),
            Some(tenant_settings("{\"limit\":2}")),
            vec![],
        );
        let changed_schema = (
            "forum".to_string(),
            Some(tenant_settings("{\"limit\":1}")),
            vec![numeric_field("limit", "integer")],
        );
        let other = ("blog".to_string(), None, vec![]);
        assert!(should_reset_settings_draft(None, Some(&old), false));
        assert!(!should_reset_settings_draft(Some(&old), Some(&old), false));
        assert!(!should_reset_settings_draft(Some(&old), Some(&old), true));
        assert!(!should_reset_settings_draft(
            Some(&old),
            Some(&changed),
            true
        ));
        assert!(!should_reset_settings_draft(
            Some(&old),
            Some(&changed_schema),
            true
        ));
        assert!(should_reset_settings_draft(
            Some(&old),
            Some(&changed),
            false
        ));
        assert!(should_reset_settings_draft(Some(&old), Some(&other), true));
        assert!(should_reset_settings_draft(Some(&old), None, true));
    }

    #[test]
    fn settings_revision_belongs_to_the_snapshot() {
        let snapshot = tenant_settings("{}");
        assert_eq!(
            settings_expected_revision(Some(&snapshot), Some(12)),
            Some(7)
        );
        assert_eq!(settings_expected_revision(None, Some(12)), None);
        assert_eq!(settings_expected_revision(None, Some(0)), Some(0));
        assert_eq!(settings_expected_revision(None, None), None);
    }

    #[test]
    fn settings_payload_preserves_unknown_and_unchanged_values() {
        let field = numeric_field("limit", "integer");
        let source = tenant_settings("{\"limit\":7,\"future\":{\"large\":18446744073709551615}}");
        let schema = [field];
        let baseline = validate_settings_snapshot(&schema, Some(&source)).unwrap();
        let initial = build_settings_form_draft(&schema, Some(&source)).unwrap();
        let mut draft = initial.clone();
        draft.insert("limit".to_string(), "9".to_string());
        let payload = schema_settings_payload(&schema, &draft, &initial, baseline.clone()).unwrap();
        let decoded: serde_json::Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(decoded["limit"], 9);
        assert_eq!(decoded["future"]["large"], serde_json::json!(u64::MAX));
        draft.insert("limit".to_string(), "-".to_string());
        assert!(schema_settings_payload(&schema, &draft, &initial, baseline.clone()).is_err());
        draft.insert("limit".to_string(), String::new());
        let payload = schema_settings_payload(&schema, &draft, &initial, baseline).unwrap();
        let decoded: serde_json::Value = serde_json::from_str(&payload).unwrap();
        assert!(decoded.get("limit").is_none());
        assert!(decoded.get("future").is_some());

        let absent = build_settings_form_draft(&schema, None).unwrap();
        let untouched =
            schema_settings_payload(&schema, &absent, &absent, serde_json::Map::new()).unwrap();
        assert_eq!(untouched, "{}");
    }

    #[test]
    fn registry_freshness_formatting_is_stable() {
        assert_eq!(
            registry_status_label(MarketplaceRegistryStatus::Ready),
            "Ready"
        );
        assert_eq!(format_registry_last_success(None), "Never");
        assert_eq!(
            format_registry_last_success(Some(0)),
            "1970-01-01T00:00:00Z"
        );
    }
}
