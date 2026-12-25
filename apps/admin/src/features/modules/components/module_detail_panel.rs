use super::detail::governance_form::GovernanceForm;
use super::detail::metadata_checklist_view::MetadataChecklistView;
use super::detail::version_trail::VersionTrailView;
use leptos::prelude::*;
use leptos::task::spawn_local;
use std::collections::HashMap;

use crate::entities::module::model::{MarketplaceModuleVersion, RegistryReleaseLifecycle};
use crate::entities::module::{MarketplaceModule, ModuleSettingField, TenantModule};
use crate::features::modules::transport::{self, RegistryMutationResult, RegistryPublishStatus};
use crate::shared::ui::Button;
use crate::{Locale, use_admin_locale};

use super::detail::{
    governance::{
        automated_check_label, curl_snippet_for_live_api_action,
        destructive_governance_confirmation_message, follow_up_gate_label,
        follow_up_gate_status_summary, governance_action_reason_code_required,
        governance_action_reason_code_validation_message, governance_action_reason_required,
        governance_event_summary, governance_event_title, is_registry_lifecycle_receipt,
        is_registry_review_receipt, is_reviewed_request_status, latest_automated_checks,
        latest_validation_event, latest_validation_job_event, lifecycle_detail_lines,
        merge_governance_actions, moderation_history_badge_label, moderation_history_badge_status,
        moderation_history_context_lines, moderation_history_events, registry_governance_hint,
        registry_live_api_action_lines, registry_mutation_result_summary,
        registry_next_action_lines, registry_operator_command_lines,
        registry_request_is_review_ready, registry_request_status_badge_classes,
        registry_review_policy_lines, registry_validation_outcome_summary, status_eq,
        validation_feedback_badge_classes, validation_job_event_context_lines,
        validation_stage_recent_history, validation_stage_status_summary,
    },
    humanize_setting_key, humanize_token,
    json_editor::{ComplexSettingEditor, setting_option_draft_value, setting_option_label},
    metadata::marketplace_metadata_checklist,
};

fn tr(locale: Locale, en: &'static str, ru: &'static str) -> &'static str {
    match locale {
        Locale::Ru => ru,
        _ => en,
    }
}

#[component]
fn LocalizedShopUrlsEditor(
    locale: Locale,
    value: Signal<String>,
    disabled: Signal<bool>,
    on_input: Callback<String>,
) -> impl IntoView {
    use rustok_auth_ui::ui::leptos::hooks::use_auth;
    use rustok_ui_leptos::Input;
    use serde_json::{Map, Value};

    fn object(value: &str) -> Option<Map<String, Value>> {
        if value.trim().is_empty() {
            return Some(Map::new());
        }
        match rustok_settings::parse_settings_json(value).ok()? {
            Value::Object(object) => Some(object),
            _ => None,
        }
    }

    let auth = use_auth();
    let generation = Memo::new(move |_| {
        let scope = auth.client_scope();
        scope.is_ready().then_some(scope.generation)
    });
    let policy = Resource::new(
        move || generation.get(),
        |generation| async move {
            let generation = generation?;
            let languages = rustok_tenant_admin::site_languages()
                .await
                .ok()
                .map(|policy| {
                    policy
                        .languages
                        .into_iter()
                        .filter(|language| language.is_enabled)
                        .map(|language| (language.locale, language.native_name))
                        .collect::<Vec<_>>()
                });
            Some((generation, languages))
        },
    );
    let fallback = move || {
        view! {
            <ComplexSettingEditor
                field_type="object".to_string()
                placeholder=r#"{"en":"shopper","ru":"magazin"}"#
                array_item_type=None
                schema_shape=None
                value
                disabled
                on_input
            />
        }
        .into_any()
    };
    view! {
        <Suspense fallback=|| ()>
            {move || {
                let Some(current) = generation.get() else { return ().into_any() };
                let Some((resolved, result)) = policy.get().flatten() else { return ().into_any() };
                if resolved != current {
                    return ().into_any();
                }
                let Some(languages) = result else { return fallback() };
                if languages.is_empty() || object(&value.get_untracked()).is_none() {
                    return fallback();
                }
                view! {
                    <div class="space-y-2">
                        <p class="text-xs text-muted-foreground">
                            {tr(locale, "Enter one address segment per site language. Leave blank to use shop.", "Введите один сегмент адреса на язык сайта. Если оставить поле пустым, будет использован shop.")}
                        </p>
                        {languages.into_iter().map(|(locale_code, native_name)| {
                            let label = format!("{native_name} ({locale_code})");
                            let input_id = format!("storefront-shop-url-{locale_code}");
                            let code = StoredValue::new(locale_code);
                            let text = Signal::derive(move || {
                                object(&value.get()).and_then(|mut map| map.remove(&code.get_value()))
                                    .and_then(|value| value.as_str().map(str::to_owned))
                                    .unwrap_or_default()
                            });
                            view! {
                                <div class="space-y-1">
                                    <label for=input_id.clone() class="text-sm font-medium text-card-foreground">{label}</label>
                                    <Input
                                        id=input_id
                                        placeholder="shop"
                                        disabled
                                        derived_value=text
                                        on_change=Callback::new(move |segment: String| {
                                            if disabled.get_untracked() || generation.get_untracked() != Some(current) {
                                                return;
                                            }
                                            let Some(mut map) = object(&value.get_untracked()) else { return };
                                            if segment.trim().is_empty() {
                                                map.remove(&code.get_value());
                                            } else {
                                                map.insert(code.get_value(), Value::String(segment));
                                            }
                                            on_input.run(Value::Object(map).to_string());
                                        })
                                    />
                                </div>
                            }
                        }).collect_view()}
                    </div>
                }.into_any()
            }}
        </Suspense>
    }
}

fn short_checksum(value: Option<&str>) -> Option<String> {
    let value = value?;
    if value.len() > 16 {
        Some(format!("{}...", &value[..12]))
    } else {
        Some(value.to_string())
    }
}

#[cfg(target_arch = "wasm32")]
fn copy_text_to_clipboard(text: &str) {
    if let Some(window) = web_sys::window() {
        let navigator = window.navigator();
        let clipboard = navigator.clipboard();
        drop(clipboard.write_text(text));
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn copy_text_to_clipboard(_text: &str) {}

fn latest_active_registry_version(module: &MarketplaceModule) -> Option<&MarketplaceModuleVersion> {
    module.versions.iter().find(|version| !version.yanked)
}

fn setting_field_hint(field: &ModuleSettingField, locale: Locale) -> Option<String> {
    let mut parts = Vec::new();
    if field.required {
        parts.push(tr(locale, "Required", "Обязательно").to_string());
    }
    if let Some(default) = &field.default_value {
        parts.push(format!(
            "{}: {}",
            tr(locale, "Default", "По умолчанию"),
            default
        ));
    }
    match (field.min, field.max) {
        (Some(min), Some(max)) => parts.push(format!(
            "{}: {}..{}",
            tr(locale, "Range", "Диапазон"),
            min,
            max
        )),
        (Some(min), None) => parts.push(format!("{}: {}", tr(locale, "Min", "Минимум"), min)),
        (None, Some(max)) => parts.push(format!("{}: {}", tr(locale, "Max", "Максимум"), max)),
        (None, None) => {}
    }
    if !field.options.is_empty() {
        parts.push(format!(
            "{}: {}",
            tr(locale, "Options", "Опции"),
            field
                .options
                .iter()
                .map(setting_option_label)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !field.object_keys.is_empty() {
        parts.push(format!(
            "{}: {}",
            tr(locale, "Object keys", "Ключи объекта"),
            field
                .object_keys
                .iter()
                .map(|key| humanize_setting_key(key))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if let Some(item_type) = field.item_type.as_deref() {
        parts.push(format!(
            "{}: {}",
            tr(locale, "Array items", "Array items"),
            humanize_token(item_type)
        ));
    }

    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn setting_field_placeholder(field: &ModuleSettingField) -> Option<&'static str> {
    match field.value_type.as_str() {
        "object" => Some("{\n  \"key\": \"value\"\n}"),
        "array" => Some("[\n  \"item\"\n]"),
        "json" | "any" => Some("{\n  \"any\": true\n}"),
        _ => None,
    }
}

#[derive(Clone)]
pub struct ModuleDetailPanelInput {
    pub admin_surface: String,
    pub selected_slug: String,
    pub module: Option<MarketplaceModule>,
    pub tenant_module: Option<TenantModule>,
    pub settings_schema: Vec<ModuleSettingField>,
    pub settings_hide_raw: Signal<bool>,
    pub settings_form_supported: Signal<bool>,
    pub settings_form_draft: Signal<HashMap<String, String>>,
    pub settings_draft: Signal<String>,
    pub settings_editable: Signal<bool>,
    pub settings_snapshot_invalid: Signal<bool>,
    pub settings_draft_conflict: Signal<bool>,
    pub settings_saving: Signal<bool>,
    pub loading: Signal<bool>,
    pub access_token: Signal<Option<String>>,
    pub tenant_slug: Signal<Option<String>>,
    pub on_settings_field_input: Callback<(String, String)>,
    pub on_settings_input: Callback<String>,
    pub on_discard_settings_draft: Callback<()>,
    pub on_save_settings: Callback<()>,
    pub on_refresh_detail: Callback<()>,
    pub on_close: Callback<()>,
}

#[component]
pub fn ModuleDetailPanel(input: ModuleDetailPanelInput) -> impl IntoView {
    let ModuleDetailPanelInput {
        admin_surface,
        selected_slug,
        module,
        tenant_module,
        settings_schema,
        settings_hide_raw,
        settings_form_supported,
        settings_form_draft,
        settings_draft,
        settings_editable,
        settings_snapshot_invalid,
        settings_draft_conflict,
        settings_saving,
        loading,
        access_token,
        tenant_slug,
        on_settings_field_input,
        on_settings_input,
        on_discard_settings_draft,
        on_save_settings,
        on_refresh_detail,
        on_close,
    } = input;
    let locale = use_admin_locale().current();
    let detail = module.clone();
    let detail_for_body = StoredValue::new(module.clone());
    let admin_surface_for_body = StoredValue::new(admin_surface.clone());
    let selected_slug_for_body = StoredValue::new(selected_slug.clone());
    let tenant_module_for_body = StoredValue::new(tenant_module.clone());
    let settings_schema_for_body = StoredValue::new(settings_schema.clone());
    let (governance_reason, set_governance_reason) = signal(String::new());
    let (governance_reason_code, set_governance_reason_code) = signal(String::new());
    let (governance_new_owner_user_id, set_governance_new_owner_user_id) = signal(String::new());
    let (governance_dry_run, set_governance_dry_run) = signal(false);
    let (governance_submitting, set_governance_submitting) = signal(false);
    let (governance_feedback, set_governance_feedback) = signal(None::<String>);
    let (governance_error, set_governance_error) = signal(None::<String>);
    let (governance_result, set_governance_result) = signal(None::<RegistryMutationResult>);
    let (governance_confirmation_action, set_governance_confirmation_action) =
        signal(None::<String>);
    let review_confirmation = RwSignal::new(None::<String>);
    let review_keys = RwSignal::new(HashMap::<String, String>::new());
    let (governance_intent_action, set_governance_intent_action) = signal(None::<String>);
    let (governance_status_contract, set_governance_status_contract) =
        signal(None::<RegistryPublishStatus>);
    let (governance_status_contract_loading, set_governance_status_contract_loading) =
        signal(false);
    let (governance_status_contract_error, set_governance_status_contract_error) =
        signal(None::<String>);
    let (governance_contract_refresh_nonce, set_governance_contract_refresh_nonce) = signal(0u32);
    Effect::new(move |_| {
        let _scope = (access_token.get(), tenant_slug.get());
        review_keys.set(HashMap::new());
        review_confirmation.set(None);
        set_governance_confirmation_action.set(None);
    });
    let status_request_id = module.as_ref().and_then(|module| {
        module
            .registry_lifecycle
            .as_ref()
            .and_then(|lifecycle| lifecycle.latest_request.as_ref())
            .map(|request| request.id.clone())
    });

    Effect::new(move |_| {
        let Some(request_id) = status_request_id.clone() else {
            set_governance_status_contract.set(None);
            set_governance_status_contract_loading.set(false);
            set_governance_status_contract_error.set(None);
            return;
        };

        let requested_refresh_nonce = governance_contract_refresh_nonce.get();
        let token = access_token.get();
        let tenant = tenant_slug.get();

        if token.is_none() {
            set_governance_status_contract.set(None);
            set_governance_status_contract_loading.set(false);
            set_governance_status_contract_error.set(None);
            return;
        }

        set_governance_status_contract.set(None);
        set_governance_status_contract_loading.set(true);
        set_governance_status_contract_error.set(None);

        spawn_local(async move {
            let requested_token = token.clone();
            let requested_tenant = tenant.clone();
            let current = || {
                governance_contract_refresh_nonce.get_untracked() == requested_refresh_nonce
                    && access_token.get_untracked() == requested_token
                    && tenant_slug.get_untracked() == requested_tenant
            };
            match transport::fetch_registry_publish_request_status(request_id, token, tenant).await
            {
                Ok(status) => {
                    if current() {
                        set_governance_status_contract.set(Some(status));
                        set_governance_status_contract_error.set(None);
                    }
                }
                Err(error) => {
                    if current() {
                        set_governance_status_contract.set(None);
                        set_governance_status_contract_error.set(Some(error.to_string()));
                    }
                }
            }

            if current() {
                set_governance_status_contract_loading.set(false);
            }
        });
    });

    view! {
        <div class="rounded-xl border border-primary/20 bg-primary/5 p-6 shadow-sm">
            <div class="flex items-start justify-between gap-3">
                <div class="space-y-1">
                    <h3 class="text-base font-semibold text-card-foreground">
                        {tr(locale, "Module detail", "Детали модуля")}
                    </h3>
                    <p class="text-sm text-muted-foreground">
                        {match detail.as_ref() {
                            Some(module) => format!(
                                "{} {}",
                                module.name
                                ,
                                tr(
                                    locale,
                                    "metadata from the internal marketplace catalog.",
                                    "— метаданные из внутреннего marketplace-каталога.",
                                )
                            ),
                            None if loading.get() => format!(
                                "{} {}",
                                tr(locale, "Loading", "Загрузка"),
                                selected_slug
                            ),
                            None => format!(
                                "{} {}.",
                                tr(locale, "No catalog entry resolved for", "Не удалось найти запись каталога для"),
                                selected_slug
                            ),
                        }}
                    </p>
                </div>
                <button
                    type="button"
                    class="inline-flex items-center justify-center rounded-md border border-border bg-background px-3 py-2 text-sm font-medium text-foreground transition-colors hover:bg-accent"
                    on:click=move |_| on_close.run(())
                >
                    {tr(locale, "Close", "Закрыть")}
                </button>
            </div>

            <Show
                when=move || detail.is_some()
                fallback=move || view! {
                    <p class="mt-4 text-sm text-muted-foreground">
                        {tr(
                            locale,
                            "The selected module is not available in the current catalog snapshot.",
                            "Выбранный модуль недоступен в текущем снимке каталога.",
                        )}
                    </p>
                }
            >
                {move || {
                    detail_for_body.get_value().as_ref().map(|module| {
                        let module = module.clone();
                        let module_name = module.name.clone();
                        let module_tags = module.tags.clone();
                        let module_tags_for_show = module_tags.clone();
                        let module_icon_url = module.icon_url.clone();
                        let module_banner_url = module.banner_url.clone();
                        let module_banner_url_for_body = module_banner_url.clone();
                        let module_screenshots = module.screenshots.clone();
                        let module_screenshots_for_body = module_screenshots.clone();
                        let has_marketplace_visuals = module_banner_url.is_some() || !module_screenshots.is_empty();
                        let has_marketplace_screenshots = !module_screenshots.is_empty();
                        let metadata_checklist = marketplace_metadata_checklist(&module, locale);
                        let metadata_checklist_for_show = metadata_checklist.clone();
                        let metadata_required_issues = metadata_checklist
                            .iter()
                            .filter(|item| item.state == "warn" && item.priority == "required")
                            .count();
                        let metadata_recommended_gaps = metadata_checklist
                            .iter()
                            .filter(|item| item.state == "warn" && item.priority == "recommended")
                            .count();
                        let metadata_ready_count = metadata_checklist
                            .iter()
                            .filter(|item| item.state == "ready")
                            .count();
                        let version_trail = module.versions.clone().into_iter().take(5).collect::<Vec<_>>();
                        let latest_release = latest_active_registry_version(&module).cloned();
                        let latest_registry_request = module
                            .registry_lifecycle
                            .as_ref()
                            .and_then(|lifecycle| lifecycle.latest_request.clone());
                        let registry_owner_binding = module
                            .registry_lifecycle
                            .as_ref()
                            .and_then(|lifecycle| lifecycle.owner_binding.clone());
                        let latest_registry_release = module
                            .registry_lifecycle
                            .as_ref()
                            .and_then(|lifecycle| lifecycle.latest_release.clone());
                        let lifecycle_note_lines =
                            lifecycle_detail_lines(
                                latest_registry_request.as_ref(),
                                latest_registry_release.as_ref(),
                                registry_owner_binding.as_ref(),
                                locale,
                            );
                        let lifecycle_note_lines_for_show = lifecycle_note_lines.clone();
                        let review_policy_lines = registry_review_policy_lines(
                            latest_registry_request.as_ref(),
                            latest_registry_release.as_ref(),
                            registry_owner_binding.as_ref(),
                            locale,
                        );
                        let review_policy_lines_for_show = review_policy_lines.clone();
                        let next_action_lines = if latest_registry_request.is_some() { registry_next_action_lines(
                            &module,
                            latest_registry_request.as_ref(),
                            latest_registry_release.as_ref(),
                            registry_owner_binding.as_ref(),
                            module
                                .registry_lifecycle
                                .as_ref()
                                .map(|lifecycle| lifecycle.validation_stages.as_slice())
                                .unwrap_or(&[]),
                            locale,
                        ) } else { Vec::new() };
                        let next_action_lines_for_show = next_action_lines.clone();
                        let operator_command_lines = if latest_registry_request.is_some() { registry_operator_command_lines(
                            &module,
                            latest_registry_request.as_ref(),
                            latest_registry_release.as_ref(),
                            registry_owner_binding.as_ref(),
                            module
                                .registry_lifecycle
                                .as_ref()
                                .map(|lifecycle| lifecycle.validation_stages.as_slice())
                                .unwrap_or(&[]),
                        ) } else { Vec::new() };
                        let operator_command_lines_for_show = operator_command_lines.clone();
                        let live_api_action_lines = registry_live_api_action_lines(
                            &module,
                            latest_registry_request.as_ref(),
                            latest_registry_release.as_ref(),
                            registry_owner_binding.as_ref(),
                            module
                                .registry_lifecycle
                                .as_ref()
                                .map(|lifecycle| lifecycle.validation_stages.as_slice())
                                .unwrap_or(&[]),
                            locale,
                        );
                        let live_api_action_lines_for_show = live_api_action_lines.clone();
                        let summary_governance_actions = module
                            .registry_lifecycle
                            .as_ref()
                            .map(|lifecycle| lifecycle.governance_actions.clone())
                            .unwrap_or_default();
                        let summary_release_management_actions = summary_governance_actions
                            .iter()
                            .filter(|action| {
                                action.key.eq_ignore_ascii_case("owner_transfer")
                                    || action.key.eq_ignore_ascii_case("yank")
                            })
                            .cloned()
                            .collect::<Vec<_>>();
                        let recent_governance_events = module
                            .registry_lifecycle
                            .as_ref()
                            .map(|lifecycle| lifecycle.recent_events.clone())
                            .unwrap_or_default();
                        let recent_moderation_history =
                            moderation_history_events(&recent_governance_events, 6);
                        let validation_stages = module
                            .registry_lifecycle
                            .as_ref()
                            .map(|lifecycle| lifecycle.validation_stages.clone())
                            .unwrap_or_default();
                        let validation_stages_for_show =
                            StoredValue::new(validation_stages.clone());
                        let follow_up_gates = module
                            .registry_lifecycle
                            .as_ref()
                            .map(|lifecycle| lifecycle.follow_up_gates.clone())
                            .unwrap_or_default();
                        let follow_up_gates_for_show = StoredValue::new(follow_up_gates.clone());
                        let recent_governance_events_for_show =
                            StoredValue::new(recent_governance_events.clone());
                        let recent_moderation_history_for_show =
                            StoredValue::new(recent_moderation_history.clone());
                        let validation_warning_items = latest_registry_request
                            .as_ref()
                            .map(|request| request.warnings.clone())
                            .unwrap_or_default();
                        let validation_error_items = latest_registry_request
                            .as_ref()
                            .map(|request| request.errors.clone())
                            .unwrap_or_default();
                        let validation_rejection_reason = latest_registry_request
                            .as_ref()
                            .and_then(|request| request.rejection_reason.clone())
                            .filter(|value| !value.trim().is_empty());
                        let validation_outcome_summary = latest_registry_request
                            .as_ref()
                            .and_then(|request| {
                                registry_validation_outcome_summary(
                                    request,
                                    &recent_governance_events,
                                    locale,
                                )
                            });
                        let review_ready = latest_registry_request
                            .as_ref()
                            .is_some_and(registry_request_is_review_ready);
                        let latest_validation_event_summary = latest_validation_event(&recent_governance_events)
                            .map(|event| {
                                (
                                    governance_event_title(&event.event_type, locale),
                                    governance_event_summary(event, locale),
                                    event.created_at.clone(),
                                    event.actor.clone(),
                                )
                            });
                        let automated_check_items = latest_automated_checks(&recent_governance_events);
                        let automated_check_items_for_show =
                            StoredValue::new(automated_check_items.clone());
                        let latest_validation_job_summary = latest_validation_job_event(
                            &recent_governance_events,
                        )
                        .map(|event| {
                            (
                                governance_event_title(&event.event_type, locale),
                                governance_event_summary(event, locale),
                                event.created_at.clone(),
                                event.actor.clone(),
                                validation_job_event_context_lines(event, locale),
                            )
                        });
                        let follow_up_gate_summary =
                            follow_up_gate_status_summary(&follow_up_gates, locale);
                        let validation_stage_summary =
                            validation_stage_status_summary(&validation_stages, locale);
                        let validation_warning_items_for_show =
                            StoredValue::new(validation_warning_items.clone());
                        let validation_error_items_for_show =
                            StoredValue::new(validation_error_items.clone());
                        let has_validation_warnings = !validation_warning_items.is_empty();
                        let has_validation_errors = !validation_error_items.is_empty();
                        let has_automated_check_items = !automated_check_items.is_empty();
                        let show_validation_summary = has_validation_warnings
                            || has_validation_errors
                            || validation_rejection_reason.is_some()
                            || validation_outcome_summary.is_some()
                            || review_ready
                            || latest_validation_event_summary.is_some()
                            || latest_validation_job_summary.is_some()
                            || has_automated_check_items;
                        let show_follow_up_gates = !follow_up_gates.is_empty();
                        let show_validation_stages = !validation_stages.is_empty();
                        let governance_hint = registry_governance_hint(&module, locale);
                        let checksum = short_checksum(module.checksum_sha256.as_deref());
                        let request_id = latest_registry_request.as_ref().map(|request| request.id.clone());
                        let request_revision_floor = latest_registry_request.as_ref().map_or(0, |request| request.revision);
                        let has_request_status_contract = latest_registry_request.is_some();
                        let summary_release_management_actions_for_form =
                            summary_release_management_actions.clone();
                        let governance_actions_for_form = Memo::new(move |_| {
                            let request_level_actions = governance_status_contract
                                .get()
                                .map(|status| status.governance_actions)
                                .unwrap_or_default();
                            merge_governance_actions(
                                &request_level_actions,
                                &summary_release_management_actions_for_form,
                            )
                        });
                        let show_interactive_governance_form = latest_registry_request.is_some()
                            || !summary_release_management_actions.is_empty();
                        let release_version = latest_registry_release
                            .as_ref()
                            .map(|release| release.version.clone())
                            .unwrap_or_else(|| module.latest_version.clone());
                        let module_slug_for_actions = module.slug.clone();
                        let admin_surface = admin_surface_for_body.get_value();
                        let primary_here = module
                            .recommended_admin_surfaces
                            .iter()
                            .any(|surface| surface == &admin_surface);
                        let showcase_here = module
                            .showcase_admin_surfaces
                            .iter()
                            .any(|surface| surface == &admin_surface);
                        let on_validate_request = {
                            let request_id = request_id.clone();
                            let module_slug_for_actions = module_slug_for_actions.clone();
                            Callback::new(move |_| {
                                if governance_submitting.get_untracked() || governance_status_contract_loading.get_untracked() { return; }
                                set_governance_intent_action.set(Some("validate".to_string()));
                                set_governance_confirmation_action.set(None);
                                let Some(request_id) = request_id.clone() else {
                                    set_governance_error.set(Some(
                                        tr(locale, "No publish request available.", "Нет доступного publish-запроса.")
                                            .to_string(),
                                    ));
                                    return;
                                };
                                let Some(status) = governance_status_contract.get_untracked().filter(|status|
                                    is_reviewed_request_status(status, &request_id, &module_slug_for_actions, request_revision_floor, "validate")
                                ) else {
                                    set_governance_error.set(Some(tr(locale, "Refresh the registry status before validating.", "Обновите статус registry перед валидацией.").to_string()));
                                    return;
                                };
                                let dry_run = governance_dry_run.get_untracked();
                                let retry_rejected = status.status == "rejected";
                                let identity = serde_json::json!([
                                    "validate", tenant_slug.get_untracked(), request_id, status.slug, status.version,
                                    status.revision, retry_rejected, dry_run
                                ]).to_string();
                                let idempotency_key = review_keys.with_untracked(|keys| keys.get(&identity).cloned()).unwrap_or_else(|| {
                                    let key = uuid::Uuid::new_v4().to_string();
                                    review_keys.update(|keys| { keys.insert(identity.clone(), key.clone()); });
                                    key
                                });
                                let validation = transport::RegistryPublishValidationInput {
                                    request_id, expected_revision: status.revision, retry_rejected, dry_run, idempotency_key,
                                };
                                set_governance_submitting.set(true);
                                set_governance_feedback.set(None);
                                set_governance_error.set(None);
                                let token = access_token.get_untracked();
                                let tenant = tenant_slug.get_untracked();
                                spawn_local(async move {
                                    let requested_token = token.clone();
                                    let requested_tenant = tenant.clone();
                                    let outcome = transport::validate_registry_publish_request(validation, token, tenant).await;
                                    if access_token.get_untracked() != requested_token || tenant_slug.get_untracked() != requested_tenant {
                                        set_governance_submitting.set(false);
                                        return;
                                    }
                                    match outcome {
                                        Ok(result) if is_registry_review_receipt(&result, "validate", &status, dry_run) => {
                                            review_keys.update(|keys| { keys.remove(&identity); });
                                            set_governance_feedback.set(Some(
                                                registry_mutation_result_summary(&result, locale),
                                            ));
                                            set_governance_result.set(Some(result));
                                        }
                                        Ok(_) => set_governance_error.set(Some(tr(locale, "Registry validation outcome not confirmed: mismatched receipt.", "Результат validation не подтверждён: ответ не соответствует запросу.").into())),
                                        Err(error) => {
                                            set_governance_error.set(Some(format!("{}: {error}", tr(locale, "Registry validation outcome not confirmed", "Результат validation не подтверждён"))));
                                        }
                                    }
                                    set_governance_contract_refresh_nonce.update(|value| *value += 1);
                                    on_refresh_detail.run(());
                                    set_governance_submitting.set(false);
                                });
                            })
                        };
                        let on_approve_request = {
                            let request_id = request_id.clone();
                            let module_slug_for_actions = module_slug_for_actions.clone();
                            Callback::new(move |_| {
                                if governance_submitting.get_untracked() || governance_status_contract_loading.get_untracked() { return; }
                                set_governance_intent_action.set(Some("approve".to_string()));
                                set_governance_confirmation_action.set(None);
                                let Some(request_id) = request_id.clone() else {
                                    set_governance_error.set(Some(
                                        tr(locale, "No publish request available.", "Нет доступного publish-запроса.")
                                            .to_string(),
                                    ));
                                    return;
                                };
                                set_governance_feedback.set(None);
                                set_governance_error.set(None);
                                let Some(status) = governance_status_contract.get_untracked().filter(|status|
                                    is_reviewed_request_status(status, &request_id, &module_slug_for_actions, request_revision_floor, "approve")
                                ) else {
                                    set_governance_error.set(Some(tr(locale, "Refresh the registry status before approving.", "Обновите статус registry перед публикацией.").into()));
                                    return;
                                };
                                let Some(expected_publisher_id) = status.approval_publisher_id.clone().filter(|id| !id.trim().is_empty()) else {
                                    set_governance_error.set(Some(tr(locale, "Missing reviewed publisher.", "Не указан проверенный издатель.").into()));
                                    return;
                                };
                                let dry_run = governance_dry_run.get_untracked();
                                let reason = if status.approval_override_required { governance_reason.get_untracked().trim().to_string() } else { String::new() };
                                let reason_code = if status.approval_override_required { governance_reason_code.get_untracked().trim().to_string() } else { String::new() };
                                let governance_actions =
                                    governance_actions_for_form.get_untracked();
                                if !dry_run
                                    && governance_action_reason_required(
                                        &governance_actions,
                                        "approve",
                                    )
                                    && reason.is_empty()
                                {
                                    set_governance_error.set(Some(
                                        tr(locale, "Reason is required.", "Нужно указать причину.")
                                            .to_string(),
                                    ));
                                    return;
                                }
                                if !dry_run
                                    && governance_action_reason_code_required(
                                        &governance_actions,
                                        "approve",
                                    )
                                    && reason_code.is_empty()
                                {
                                    set_governance_error.set(Some(
                                        tr(locale, "Reason code is required.", "Нужно указать reason code.")
                                            .to_string(),
                                    ));
                                    return;
                                }
                                if let Some(message) = governance_action_reason_code_validation_message(
                                    &governance_actions,
                                    "approve",
                                    &reason_code,
                                    locale,
                                ) {
                                    set_governance_error.set(Some(message));
                                    return;
                                }
                                let identity = serde_json::json!([
                                    "approve", tenant_slug.get_untracked(), request_id, status.slug, status.version,
                                    status.revision, expected_publisher_id, reason, reason_code, dry_run
                                ]).to_string();
                                let idempotency_key = review_keys.with_untracked(|keys| keys.get(&identity).cloned()).unwrap_or_else(|| {
                                    let key = uuid::Uuid::new_v4().to_string();
                                    review_keys.update(|keys| { keys.insert(identity.clone(), key.clone()); });
                                    key
                                });
                                let review = transport::RegistryPublishReviewInput {
                                    request_id, expected_revision: status.revision, expected_publisher_id: Some(expected_publisher_id), reason, reason_code, dry_run, idempotency_key,
                                };
                                set_governance_submitting.set(true);
                                let token = access_token.get_untracked();
                                let tenant = tenant_slug.get_untracked();
                                spawn_local(async move {
                                    let requested_token = token.clone();
                                    let requested_tenant = tenant.clone();
                                    let outcome = transport::approve_registry_publish_request(review, token, tenant).await;
                                    if access_token.get_untracked() != requested_token || tenant_slug.get_untracked() != requested_tenant {
                                        set_governance_submitting.set(false);
                                        return;
                                    }
                                    match outcome {
                                        Ok(result) if is_registry_review_receipt(&result, "approve", &status, dry_run) => {
                                            review_keys.update(|keys| { keys.remove(&identity); });
                                            set_governance_feedback.set(Some(registry_mutation_result_summary(&result, locale)));
                                            set_governance_result.set(Some(result));
                                        }
                                        Ok(_) => set_governance_error.set(Some(tr(locale, "Registry approval outcome not confirmed: mismatched receipt.", "Результат публикации не подтверждён: ответ не соответствует запросу.").into())),
                                        Err(error) => set_governance_error.set(Some(format!("{}: {error}", tr(locale, "Registry approval outcome not confirmed", "Результат публикации не подтверждён")))),
                                    }
                                    set_governance_contract_refresh_nonce.update(|value| *value += 1);
                                    on_refresh_detail.run(());
                                    set_governance_submitting.set(false);
                                });
                            })
                        };

                        let on_request_changes_request = {
                            let request_id = request_id.clone();
                            let module_slug_for_actions = module_slug_for_actions.clone();
                            Callback::new(move |_| {
                                if governance_submitting.get_untracked() || governance_status_contract_loading.get_untracked() { return; }
                                set_governance_intent_action
                                    .set(Some("request_changes".to_string()));
                                set_governance_confirmation_action.set(None);
                                let Some(request_id) = request_id.clone() else {
                                    set_governance_error.set(Some(
                                        tr(locale, "No publish request available.", "Нет доступного publish-запроса.")
                                            .to_string(),
                                    ));
                                    return;
                                };
                                let Some(status) = governance_status_contract.get_untracked().filter(|status|
                                    is_reviewed_request_status(status, &request_id, &module_slug_for_actions, request_revision_floor, "request_changes")
                                ) else {
                                    set_governance_error.set(Some(tr(locale, "Refresh the registry status before reviewing this request.", "Обновите статус registry перед принятием решения.").to_string()));
                                    return;
                                };
                                let expected_revision = status.revision;
                                let reason = governance_reason.get_untracked().trim().to_string();
                                let reason_code =
                                    governance_reason_code.get_untracked().trim().to_string();
                                let dry_run = governance_dry_run.get_untracked();
                                let governance_actions =
                                    governance_actions_for_form.get_untracked();
                                if !dry_run
                                    && governance_action_reason_required(
                                        &governance_actions,
                                        "request_changes",
                                    )
                                    && reason.is_empty()
                                {
                                    set_governance_error.set(Some(
                                        tr(locale, "Reason is required.", "Нужно указать причину.")
                                            .to_string(),
                                    ));
                                    return;
                                }
                                if !dry_run
                                    && governance_action_reason_code_required(
                                        &governance_actions,
                                        "request_changes",
                                    )
                                    && reason_code.is_empty()
                                {
                                    set_governance_error.set(Some(
                                        tr(locale, "Reason code is required.", "Нужно указать reason code.")
                                            .to_string(),
                                    ));
                                    return;
                                }
                                if let Some(message) = governance_action_reason_code_validation_message(
                                    &governance_actions,
                                    "request_changes",
                                    &reason_code,
                                    locale,
                                ) {
                                    set_governance_error.set(Some(message));
                                    return;
                                }
                                let identity = serde_json::json!([
                                    "request_changes", tenant_slug.get_untracked(), request_id,
                                    expected_revision, status.slug, status.version, reason, reason_code, dry_run
                                ]).to_string();
                                set_governance_submitting.set(true);
                                set_governance_feedback.set(None);
                                set_governance_error.set(None);
                                let token = access_token.get_untracked();
                                let tenant = tenant_slug.get_untracked();
                                let idempotency_key = review_keys.with_untracked(|keys| keys.get(&identity).cloned()).unwrap_or_else(|| {
                                    let key = uuid::Uuid::new_v4().to_string();
                                    review_keys.update(|keys| { keys.insert(identity.clone(), key.clone()); });
                                    key
                                });
                                let review = transport::RegistryPublishReviewInput {
                                    request_id, expected_revision, expected_publisher_id: None, reason, reason_code, dry_run, idempotency_key,
                                };
                                spawn_local(async move {
                                    let requested_token = token.clone();
                                    let requested_tenant = tenant.clone();
                                    let outcome = transport::request_changes_registry_publish_request(
                                        review,
                                        token,
                                        tenant,
                                    )
                                    .await;
                                    if access_token.get_untracked() != requested_token || tenant_slug.get_untracked() != requested_tenant {
                                        set_governance_submitting.set(false);
                                        return;
                                    }
                                    match outcome {
                                        Ok(result) if is_registry_review_receipt(&result, "request_changes", &status, dry_run) => {
                                            review_keys.update(|keys| { keys.remove(&identity); });
                                            set_governance_feedback.set(Some(
                                                registry_mutation_result_summary(&result, locale),
                                            ));
                                            set_governance_result.set(Some(result));

                                        }
                                        Ok(_) => set_governance_error.set(Some(tr(locale, "Registry review outcome not confirmed: mismatched receipt.", "Результат review не подтверждён: ответ не соответствует запросу.").into())),
                                        Err(error) => {
                                            set_governance_error.set(Some(format!("{}: {error}", tr(locale, "Registry review outcome not confirmed", "Результат review не подтверждён"))));
                                        }
                                    }
                                    set_governance_contract_refresh_nonce.update(|value| *value += 1);
                                    on_refresh_detail.run(());
                                    set_governance_submitting.set(false);
                                });
                            })
                        };
                        let on_hold_request = {
                            let request_id = request_id.clone();
                            let module_slug_for_actions = module_slug_for_actions.clone();
                            Callback::new(move |_| {
                                if governance_submitting.get_untracked() || governance_status_contract_loading.get_untracked() { return; }
                                set_governance_intent_action.set(Some("hold".to_string()));
                                set_governance_confirmation_action.set(None);
                                let Some(request_id) = request_id.clone() else {
                                    set_governance_error.set(Some(
                                        tr(locale, "No publish request available.", "Нет доступного publish-запроса.")
                                            .to_string(),
                                    ));
                                    return;
                                };
                                let Some(status) = governance_status_contract.get_untracked().filter(|status|
                                    is_reviewed_request_status(status, &request_id, &module_slug_for_actions, request_revision_floor, "hold")
                                ) else {
                                    set_governance_error.set(Some(tr(locale, "Refresh the registry status before reviewing this request.", "Обновите статус registry перед принятием решения.").to_string()));
                                    return;
                                };
                                let expected_revision = status.revision;
                                let reason = governance_reason.get_untracked().trim().to_string();
                                let reason_code =
                                    governance_reason_code.get_untracked().trim().to_string();
                                let dry_run = governance_dry_run.get_untracked();
                                let governance_actions =
                                    governance_actions_for_form.get_untracked();
                                if !dry_run
                                    && governance_action_reason_required(
                                        &governance_actions,
                                        "hold",
                                    )
                                    && reason.is_empty()
                                {
                                    set_governance_error.set(Some(
                                        tr(locale, "Reason is required.", "Нужно указать причину.")
                                            .to_string(),
                                    ));
                                    return;
                                }
                                if !dry_run
                                    && governance_action_reason_code_required(
                                        &governance_actions,
                                        "hold",
                                    )
                                    && reason_code.is_empty()
                                {
                                    set_governance_error.set(Some(
                                        tr(locale, "Reason code is required.", "Нужно указать reason code.")
                                            .to_string(),
                                    ));
                                    return;
                                }
                                if let Some(message) = governance_action_reason_code_validation_message(
                                    &governance_actions,
                                    "hold",
                                    &reason_code,
                                    locale,
                                ) {
                                    set_governance_error.set(Some(message));
                                    return;
                                }
                                let identity = serde_json::json!([
                                    "hold", tenant_slug.get_untracked(), request_id,
                                    expected_revision, status.slug, status.version, reason, reason_code, dry_run
                                ]).to_string();
                                set_governance_submitting.set(true);
                                set_governance_feedback.set(None);
                                set_governance_error.set(None);
                                let token = access_token.get_untracked();
                                let tenant = tenant_slug.get_untracked();
                                let idempotency_key = review_keys.with_untracked(|keys| keys.get(&identity).cloned()).unwrap_or_else(|| {
                                    let key = uuid::Uuid::new_v4().to_string();
                                    review_keys.update(|keys| { keys.insert(identity.clone(), key.clone()); });
                                    key
                                });
                                let review = transport::RegistryPublishReviewInput {
                                    request_id, expected_revision, expected_publisher_id: None, reason, reason_code, dry_run, idempotency_key,
                                };
                                spawn_local(async move {
                                    let requested_token = token.clone();
                                    let requested_tenant = tenant.clone();
                                    let outcome = transport::hold_registry_publish_request(
                                        review,
                                        token,
                                        tenant,
                                    )
                                    .await;
                                    if access_token.get_untracked() != requested_token || tenant_slug.get_untracked() != requested_tenant {
                                        set_governance_submitting.set(false);
                                        return;
                                    }
                                    match outcome {
                                        Ok(result) if is_registry_review_receipt(&result, "hold", &status, dry_run) => {
                                            review_keys.update(|keys| { keys.remove(&identity); });
                                            set_governance_feedback.set(Some(
                                                registry_mutation_result_summary(&result, locale),
                                            ));
                                            set_governance_result.set(Some(result));

                                        }
                                        Ok(_) => set_governance_error.set(Some(tr(locale, "Registry review outcome not confirmed: mismatched receipt.", "Результат review не подтверждён: ответ не соответствует запросу.").into())),
                                        Err(error) => {
                                            set_governance_error.set(Some(format!("{}: {error}", tr(locale, "Registry review outcome not confirmed", "Результат review не подтверждён"))));
                                        }
                                    }
                                    set_governance_contract_refresh_nonce.update(|value| *value += 1);
                                    on_refresh_detail.run(());
                                    set_governance_submitting.set(false);
                                });
                            })
                        };
                        let on_resume_request = {
                            let request_id = request_id.clone();
                            let module_slug_for_actions = module_slug_for_actions.clone();
                            Callback::new(move |_| {
                                if governance_submitting.get_untracked() || governance_status_contract_loading.get_untracked() { return; }
                                set_governance_intent_action.set(Some("resume".to_string()));
                                set_governance_confirmation_action.set(None);
                                let Some(request_id) = request_id.clone() else {
                                    set_governance_error.set(Some(
                                        tr(locale, "No publish request available.", "Нет доступного publish-запроса.")
                                            .to_string(),
                                    ));
                                    return;
                                };
                                let Some(status) = governance_status_contract.get_untracked().filter(|status|
                                    is_reviewed_request_status(status, &request_id, &module_slug_for_actions, request_revision_floor, "resume")
                                ) else {
                                    set_governance_error.set(Some(tr(locale, "Refresh the registry status before reviewing this request.", "Обновите статус registry перед принятием решения.").to_string()));
                                    return;
                                };
                                let expected_revision = status.revision;
                                let reason = governance_reason.get_untracked().trim().to_string();
                                let reason_code =
                                    governance_reason_code.get_untracked().trim().to_string();
                                let dry_run = governance_dry_run.get_untracked();
                                let governance_actions =
                                    governance_actions_for_form.get_untracked();
                                if !dry_run
                                    && governance_action_reason_required(
                                        &governance_actions,
                                        "resume",
                                    )
                                    && reason.is_empty()
                                {
                                    set_governance_error.set(Some(
                                        tr(locale, "Reason is required.", "Нужно указать причину.")
                                            .to_string(),
                                    ));
                                    return;
                                }
                                if !dry_run
                                    && governance_action_reason_code_required(
                                        &governance_actions,
                                        "resume",
                                    )
                                    && reason_code.is_empty()
                                {
                                    set_governance_error.set(Some(
                                        tr(locale, "Reason code is required.", "Нужно указать reason code.")
                                            .to_string(),
                                    ));
                                    return;
                                }
                                if let Some(message) = governance_action_reason_code_validation_message(
                                    &governance_actions,
                                    "resume",
                                    &reason_code,
                                    locale,
                                ) {
                                    set_governance_error.set(Some(message));
                                    return;
                                }
                                let identity = serde_json::json!([
                                    "resume", tenant_slug.get_untracked(), request_id,
                                    expected_revision, status.slug, status.version, reason, reason_code, dry_run
                                ]).to_string();
                                set_governance_submitting.set(true);
                                set_governance_feedback.set(None);
                                set_governance_error.set(None);
                                let token = access_token.get_untracked();
                                let tenant = tenant_slug.get_untracked();
                                let idempotency_key = review_keys.with_untracked(|keys| keys.get(&identity).cloned()).unwrap_or_else(|| {
                                    let key = uuid::Uuid::new_v4().to_string();
                                    review_keys.update(|keys| { keys.insert(identity.clone(), key.clone()); });
                                    key
                                });
                                let review = transport::RegistryPublishReviewInput {
                                    request_id, expected_revision, expected_publisher_id: None, reason, reason_code, dry_run, idempotency_key,
                                };
                                spawn_local(async move {
                                    let requested_token = token.clone();
                                    let requested_tenant = tenant.clone();
                                    let outcome = transport::resume_registry_publish_request(
                                        review,
                                        token,
                                        tenant,
                                    )
                                    .await;
                                    if access_token.get_untracked() != requested_token || tenant_slug.get_untracked() != requested_tenant {
                                        set_governance_submitting.set(false);
                                        return;
                                    }
                                    match outcome {
                                        Ok(result) if is_registry_review_receipt(&result, "resume", &status, dry_run) => {
                                            review_keys.update(|keys| { keys.remove(&identity); });
                                            set_governance_feedback.set(Some(
                                                registry_mutation_result_summary(&result, locale),
                                            ));
                                            set_governance_result.set(Some(result));

                                        }
                                        Ok(_) => set_governance_error.set(Some(tr(locale, "Registry review outcome not confirmed: mismatched receipt.", "Результат review не подтверждён: ответ не соответствует запросу.").into())),
                                        Err(error) => {
                                            set_governance_error.set(Some(format!("{}: {error}", tr(locale, "Registry review outcome not confirmed", "Результат review не подтверждён"))));
                                        }
                                    }
                                    set_governance_contract_refresh_nonce.update(|value| *value += 1);
                                    on_refresh_detail.run(());
                                    set_governance_submitting.set(false);
                                });
                            })
                        };
                        let on_reject_request = {
                            let request_id = request_id.clone();
                            let module_slug_for_actions = module_slug_for_actions.clone();
                            Callback::new(move |_| {
                                if governance_submitting.get_untracked() || governance_status_contract_loading.get_untracked() { return; }
                                set_governance_intent_action.set(Some("reject".to_string()));
                                let Some(request_id) = request_id.clone() else {
                                    set_governance_error.set(Some(
                                        tr(locale, "No publish request available.", "Нет доступного publish-запроса.")
                                            .to_string(),
                                    ));
                                    return;
                                };
                                let Some(status) = governance_status_contract.get_untracked().filter(|status|
                                    is_reviewed_request_status(status, &request_id, &module_slug_for_actions, request_revision_floor, "reject")
                                ) else {
                                    set_governance_error.set(Some(tr(locale, "Refresh the registry status before reviewing this request.", "Обновите статус registry перед принятием решения.").to_string()));
                                    return;
                                };
                                let expected_revision = status.revision;
                                let reason = governance_reason.get_untracked().trim().to_string();
                                let reason_code =
                                    governance_reason_code.get_untracked().trim().to_string();
                                let dry_run = governance_dry_run.get_untracked();
                                let governance_actions =
                                    governance_actions_for_form.get_untracked();
                                if !dry_run
                                    && governance_action_reason_required(
                                        &governance_actions,
                                        "reject",
                                    )
                                    && reason.is_empty()
                                {
                                    set_governance_error.set(Some(
                                        tr(locale, "Reason is required.", "Нужно указать причину.")
                                            .to_string(),
                                    ));
                                    return;
                                }
                                if !dry_run
                                    && governance_action_reason_code_required(
                                        &governance_actions,
                                        "reject",
                                    )
                                    && reason_code.is_empty()
                                {
                                    set_governance_error.set(Some(
                                        tr(locale, "Reason code is required.", "Нужно указать reason code.")
                                            .to_string(),
                                    ));
                                    return;
                                }
                                if let Some(message) = governance_action_reason_code_validation_message(
                                    &governance_actions,
                                    "reject",
                                    &reason_code,
                                    locale,
                                ) {
                                    set_governance_error.set(Some(message));
                                    return;
                                }
                                let identity = serde_json::json!([
                                    "reject", tenant_slug.get_untracked(), request_id,
                                    expected_revision, status.slug, status.version, reason, reason_code, dry_run
                                ]).to_string();
                                if !dry_run
                                    && (governance_confirmation_action.get_untracked().as_deref()
                                        != Some("reject") || review_confirmation.get_untracked().as_deref() != Some(identity.as_str()))
                                {
                                    set_governance_confirmation_action
                                        .set(Some("reject".to_string()));
                                    review_confirmation.set(Some(identity.clone()));
                                    set_governance_feedback.set(Some(
                                        destructive_governance_confirmation_message(
                                            "reject",
                                            &module_slug_for_actions,
                                            None,
                                            None,
                                            locale,
                                        ),
                                    ));
                                    set_governance_error.set(None);
                                    set_governance_result.set(None);
                                    return;
                                }
                                set_governance_confirmation_action.set(None);
                                review_confirmation.set(None);
                                set_governance_submitting.set(true);
                                set_governance_feedback.set(None);
                                set_governance_error.set(None);
                                let token = access_token.get_untracked();
                                let tenant = tenant_slug.get_untracked();
                                let idempotency_key = review_keys.with_untracked(|keys| keys.get(&identity).cloned()).unwrap_or_else(|| {
                                    let key = uuid::Uuid::new_v4().to_string();
                                    review_keys.update(|keys| { keys.insert(identity.clone(), key.clone()); });
                                    key
                                });
                                let review = transport::RegistryPublishReviewInput {
                                    request_id, expected_revision, expected_publisher_id: None, reason, reason_code, dry_run, idempotency_key,
                                };
                                spawn_local(async move {
                                    let requested_token = token.clone();
                                    let requested_tenant = tenant.clone();
                                    let outcome = transport::reject_registry_publish_request(
                                        review,
                                        token,
                                        tenant,
                                    )
                                    .await;
                                    if access_token.get_untracked() != requested_token || tenant_slug.get_untracked() != requested_tenant {
                                        set_governance_submitting.set(false);
                                        return;
                                    }
                                    match outcome {
                                        Ok(result) if is_registry_review_receipt(&result, "reject", &status, dry_run) => {
                                            review_keys.update(|keys| { keys.remove(&identity); });
                                            set_governance_feedback.set(Some(
                                                registry_mutation_result_summary(&result, locale),
                                            ));
                                            set_governance_result.set(Some(result));

                                        }
                                        Ok(_) => set_governance_error.set(Some(tr(locale, "Registry review outcome not confirmed: mismatched receipt.", "Результат review не подтверждён: ответ не соответствует запросу.").into())),
                                        Err(error) => {
                                            set_governance_error.set(Some(format!("{}: {error}", tr(locale, "Registry review outcome not confirmed", "Результат review не подтверждён"))));
                                        }
                                    }
                                    set_governance_contract_refresh_nonce.update(|value| *value += 1);
                                    on_refresh_detail.run(());
                                    set_governance_submitting.set(false);
                                });
                            })
                        };
                        let on_transfer_owner = {
                            let module_slug_for_actions = module_slug_for_actions.clone();
                            let reviewed_revision = registry_owner_binding.as_ref().map(|owner| owner.revision);
                            Callback::new(move |_| {
                                if governance_submitting.get_untracked() { return; }
                                let Some(expected_revision) = reviewed_revision.filter(|value| (1..i64::MAX).contains(value)) else {
                                    set_governance_error.set(Some(tr(locale, "Refresh registry lifecycle before proceeding.", "Обновите состояние registry перед операцией.").into()));
                                    return;
                                };
                                set_governance_intent_action
                                    .set(Some("owner_transfer".to_string()));
                                let new_owner_user_id = governance_new_owner_user_id
                                    .get_untracked()
                                    .trim()
                                    .to_string();
                                let reason = governance_reason.get_untracked().trim().to_string();
                                let reason_code =
                                    governance_reason_code.get_untracked().trim().to_string();
                                let dry_run = governance_dry_run.get_untracked();
                                let governance_actions =
                                    governance_actions_for_form.get_untracked();
                                if new_owner_user_id.is_empty() {
                                    set_governance_error.set(Some(
                                        tr(
                                            locale,
                                            "New owner user id is required.",
                                            "Нужно указать user id нового владельца."
                                        )
                                        .to_string(),
                                    ));
                                    return;
                                }
                                if !dry_run
                                    && governance_action_reason_required(
                                        &governance_actions,
                                        "owner_transfer",
                                    )
                                    && reason.is_empty()
                                {
                                    set_governance_error.set(Some(
                                        tr(locale, "Reason is required.", "Нужно указать причину.")
                                            .to_string(),
                                    ));
                                    return;
                                }
                                if !dry_run
                                    && governance_action_reason_code_required(
                                        &governance_actions,
                                        "owner_transfer",
                                    )
                                    && reason_code.is_empty()
                                {
                                    set_governance_error.set(Some(
                                        tr(locale, "Reason code is required.", "Нужно указать reason code.")
                                            .to_string(),
                                    ));
                                    return;
                                }
                                if let Some(message) = governance_action_reason_code_validation_message(
                                    &governance_actions,
                                    "owner_transfer",
                                    &reason_code,
                                    locale,
                                ) {
                                    set_governance_error.set(Some(message));
                                    return;
                                }
                                let identity = serde_json::json!([
                                    "owner_transfer", tenant_slug.get_untracked(), module_slug_for_actions, new_owner_user_id, expected_revision, reason, reason_code, dry_run
                                ]).to_string();
                                if !dry_run
                                    && (governance_confirmation_action.get_untracked().as_deref() != Some("owner-transfer")
                                        || review_confirmation.get_untracked().as_deref() != Some(identity.as_str()))
                                {
                                    set_governance_confirmation_action
                                        .set(Some("owner-transfer".to_string()));
                                    review_confirmation.set(Some(identity.clone()));
                                    set_governance_feedback.set(Some(
                                        destructive_governance_confirmation_message(
                                            "owner-transfer",
                                            &module_slug_for_actions,
                                            None,
                                            Some(&new_owner_user_id),
                                            locale,
                                        ),
                                    ));
                                    set_governance_error.set(None);
                                    set_governance_result.set(None);
                                    return;
                                }
                                set_governance_confirmation_action.set(None);
                                review_confirmation.set(None);
                                set_governance_submitting.set(true);
                                set_governance_feedback.set(None);
                                set_governance_error.set(None);
                                let token = access_token.get_untracked();
                                let tenant = tenant_slug.get_untracked();
                                let module_slug_for_actions = module_slug_for_actions.clone();
                                let idempotency_key = review_keys.with_untracked(|keys| keys.get(&identity).cloned()).unwrap_or_else(|| {
                                    let key = uuid::Uuid::new_v4().to_string();
                                    review_keys.update(|keys| { keys.insert(identity.clone(), key.clone()); });
                                    key
                                });
                                let review = transport::RegistryOwnerReviewInput {
                                    slug: module_slug_for_actions.clone(), new_owner_user_id, expected_revision, reason, reason_code, dry_run, idempotency_key,
                                };
                                spawn_local(async move {
                                    let requested_token = token.clone();
                                    let requested_tenant = tenant.clone();
                                    let outcome = transport::transfer_registry_owner(review, token, tenant).await;
                                    if access_token.get_untracked() != requested_token || tenant_slug.get_untracked() != requested_tenant {
                                        set_governance_submitting.set(false);
                                        return;
                                    }
                                    match outcome {
                                        Ok(result) if is_registry_lifecycle_receipt(&result, "owner_transfer", &module_slug_for_actions, "", dry_run) => {
                                            review_keys.update(|keys| { keys.remove(&identity); });
                                            set_governance_feedback.set(Some(registry_mutation_result_summary(&result, locale)));
                                            set_governance_result.set(Some(result));
                                        }
                                        Ok(_) => set_governance_error.set(Some(tr(locale, "Registry outcome not confirmed: mismatched receipt.", "Результат registry не подтверждён: ответ не соответствует запросу.").into())),
                                        Err(error) => set_governance_error.set(Some(format!("{}: {error}", tr(locale, "Registry outcome not confirmed", "Результат registry не подтверждён")))),
                                    }
                                    set_governance_contract_refresh_nonce.update(|value| *value += 1);
                                    on_refresh_detail.run(());
                                    set_governance_submitting.set(false);
                                });
                            })
                        };

                        let on_yank_release = {
                            let module_slug_for_actions = module_slug_for_actions.clone();
                            let release_version = release_version.clone();
                            let reviewed_revision = latest_registry_release.as_ref().map(|release| release.revision);
                            Callback::new(move |_| {
                                if governance_submitting.get_untracked() { return; }
                                let Some(expected_revision) = reviewed_revision.filter(|value| (1..i64::MAX).contains(value)) else {
                                    set_governance_error.set(Some(tr(locale, "Refresh registry lifecycle before proceeding.", "Обновите состояние registry перед операцией.").into()));
                                    return;
                                };
                                set_governance_intent_action.set(Some("yank".to_string()));
                                let reason = governance_reason.get_untracked().trim().to_string();
                                let reason_code =
                                    governance_reason_code.get_untracked().trim().to_string();
                                let dry_run = governance_dry_run.get_untracked();
                                let governance_actions =
                                    governance_actions_for_form.get_untracked();
                                if !dry_run
                                    && governance_action_reason_required(
                                        &governance_actions,
                                        "yank",
                                    )
                                    && reason.is_empty()
                                {
                                    set_governance_error.set(Some(
                                        tr(locale, "Reason is required.", "Нужно указать причину.")
                                            .to_string(),
                                    ));
                                    return;
                                }
                                if !dry_run
                                    && governance_action_reason_code_required(
                                        &governance_actions,
                                        "yank",
                                    )
                                    && reason_code.is_empty()
                                {
                                    set_governance_error.set(Some(
                                        tr(locale, "Reason code is required.", "Нужно указать reason code.")
                                            .to_string(),
                                    ));
                                    return;
                                }
                                if let Some(message) = governance_action_reason_code_validation_message(
                                    &governance_actions,
                                    "yank",
                                    &reason_code,
                                    locale,
                                ) {
                                    set_governance_error.set(Some(message));
                                    return;
                                }
                                let identity = serde_json::json!([
                                    "yank", tenant_slug.get_untracked(), module_slug_for_actions, release_version, expected_revision, reason, reason_code, dry_run
                                ]).to_string();
                                if !dry_run
                                    && (governance_confirmation_action.get_untracked().as_deref() != Some("yank")
                                        || review_confirmation.get_untracked().as_deref() != Some(identity.as_str()))
                                {
                                    set_governance_confirmation_action
                                        .set(Some("yank".to_string()));
                                    review_confirmation.set(Some(identity.clone()));
                                    set_governance_feedback.set(Some(
                                        destructive_governance_confirmation_message(
                                            "yank",
                                            &module_slug_for_actions,
                                            Some(&release_version),
                                            None,
                                            locale,
                                        ),
                                    ));
                                    set_governance_error.set(None);
                                    set_governance_result.set(None);
                                    return;
                                }
                                set_governance_confirmation_action.set(None);
                                review_confirmation.set(None);
                                set_governance_submitting.set(true);
                                set_governance_feedback.set(None);
                                set_governance_error.set(None);
                                let token = access_token.get_untracked();
                                let tenant = tenant_slug.get_untracked();
                                let module_slug_for_actions = module_slug_for_actions.clone();
                                let release_version = release_version.clone();
                                let idempotency_key = review_keys.with_untracked(|keys| keys.get(&identity).cloned()).unwrap_or_else(|| {
                                    let key = uuid::Uuid::new_v4().to_string();
                                    review_keys.update(|keys| { keys.insert(identity.clone(), key.clone()); });
                                    key
                                });
                                let review = transport::RegistryReleaseReviewInput {
                                    slug: module_slug_for_actions.clone(), version: release_version.clone(), expected_revision, reason, reason_code, dry_run, idempotency_key,
                                };
                                spawn_local(async move {
                                    let requested_token = token.clone();
                                    let requested_tenant = tenant.clone();
                                    let outcome = transport::yank_registry_release(review, token, tenant).await;
                                    if access_token.get_untracked() != requested_token || tenant_slug.get_untracked() != requested_tenant {
                                        set_governance_submitting.set(false);
                                        return;
                                    }
                                    match outcome {
                                        Ok(result) if is_registry_lifecycle_receipt(&result, "yank", &module_slug_for_actions, &release_version, dry_run) => {
                                            review_keys.update(|keys| { keys.remove(&identity); });
                                            set_governance_feedback.set(Some(registry_mutation_result_summary(&result, locale)));
                                            set_governance_result.set(Some(result));
                                        }
                                        Ok(_) => set_governance_error.set(Some(tr(locale, "Registry outcome not confirmed: mismatched receipt.", "Результат registry не подтверждён: ответ не соответствует запросу.").into())),
                                        Err(error) => set_governance_error.set(Some(format!("{}: {error}", tr(locale, "Registry outcome not confirmed", "Результат registry не подтверждён")))),
                                    }
                                    set_governance_contract_refresh_nonce.update(|value| *value += 1);
                                    on_refresh_detail.run(());
                                    set_governance_submitting.set(false);
                                });
                            })
                        };

                        let on_unyank_release = {
                            let module_slug_for_actions = module_slug_for_actions.clone();
                            let release_version = release_version.clone();
                            let reviewed_revision = latest_registry_release.as_ref().map(|release| release.revision);
                            Callback::new(move |_| {
                                if governance_submitting.get_untracked() { return; }
                                let Some(expected_revision) = reviewed_revision.filter(|value| (1..i64::MAX).contains(value)) else {
                                    set_governance_error.set(Some(tr(locale, "Refresh registry lifecycle before proceeding.", "Обновите состояние registry перед операцией.").into()));
                                    return;
                                };
                                set_governance_intent_action.set(Some("unyank".to_string()));
                                let reason = governance_reason.get_untracked().trim().to_string();
                                let reason_code =
                                    governance_reason_code.get_untracked().trim().to_string();
                                let dry_run = governance_dry_run.get_untracked();
                                let governance_actions =
                                    governance_actions_for_form.get_untracked();
                                if !dry_run
                                    && governance_action_reason_required(
                                        &governance_actions,
                                        "unyank",
                                    )
                                    && reason.is_empty()
                                {
                                    set_governance_error.set(Some(
                                        tr(locale, "Reason is required.", "Нужно указать причину.")
                                            .to_string(),
                                    ));
                                    return;
                                }
                                if !dry_run
                                    && governance_action_reason_code_required(
                                        &governance_actions,
                                        "unyank",
                                    )
                                    && reason_code.is_empty()
                                {
                                    set_governance_error.set(Some(
                                        tr(locale, "Reason code is required.", "Нужно указать reason code.")
                                            .to_string(),
                                    ));
                                    return;
                                }
                                if let Some(message) = governance_action_reason_code_validation_message(
                                    &governance_actions,
                                    "unyank",
                                    &reason_code,
                                    locale,
                                ) {
                                    set_governance_error.set(Some(message));
                                    return;
                                }
                                let identity = serde_json::json!([
                                    "unyank", tenant_slug.get_untracked(), module_slug_for_actions, release_version, expected_revision, reason, reason_code, dry_run
                                ]).to_string();
                                if !dry_run
                                    && (governance_confirmation_action.get_untracked().as_deref() != Some("unyank")
                                        || review_confirmation.get_untracked().as_deref() != Some(identity.as_str()))
                                {
                                    set_governance_confirmation_action
                                        .set(Some("unyank".to_string()));
                                    review_confirmation.set(Some(identity.clone()));
                                    set_governance_feedback.set(Some(
                                        destructive_governance_confirmation_message(
                                            "unyank",
                                            &module_slug_for_actions,
                                            Some(&release_version),
                                            None,
                                            locale,
                                        ),
                                    ));
                                    set_governance_error.set(None);
                                    set_governance_result.set(None);
                                    return;
                                }
                                set_governance_confirmation_action.set(None);
                                review_confirmation.set(None);
                                set_governance_submitting.set(true);
                                set_governance_feedback.set(None);
                                set_governance_error.set(None);
                                let token = access_token.get_untracked();
                                let tenant = tenant_slug.get_untracked();
                                let module_slug_for_actions = module_slug_for_actions.clone();
                                let release_version = release_version.clone();
                                let idempotency_key = review_keys.with_untracked(|keys| keys.get(&identity).cloned()).unwrap_or_else(|| {
                                    let key = uuid::Uuid::new_v4().to_string();
                                    review_keys.update(|keys| { keys.insert(identity.clone(), key.clone()); });
                                    key
                                });
                                let review = transport::RegistryReleaseReviewInput {
                                    slug: module_slug_for_actions.clone(), version: release_version.clone(), expected_revision, reason, reason_code, dry_run, idempotency_key,
                                };
                                spawn_local(async move {
                                    let requested_token = token.clone();
                                    let requested_tenant = tenant.clone();
                                    let outcome = transport::unyank_registry_release(review, token, tenant).await;
                                    if access_token.get_untracked() != requested_token || tenant_slug.get_untracked() != requested_tenant {
                                        set_governance_submitting.set(false);
                                        return;
                                    }
                                    match outcome {
                                        Ok(result) if is_registry_lifecycle_receipt(&result, "unyank", &module_slug_for_actions, &release_version, dry_run) => {
                                            review_keys.update(|keys| { keys.remove(&identity); });
                                            set_governance_feedback.set(Some(registry_mutation_result_summary(&result, locale)));
                                            set_governance_result.set(Some(result));
                                        }
                                        Ok(_) => set_governance_error.set(Some(tr(locale, "Registry outcome not confirmed: mismatched receipt.", "Результат registry не подтверждён: ответ не соответствует запросу.").into())),
                                        Err(error) => set_governance_error.set(Some(format!("{}: {error}", tr(locale, "Registry outcome not confirmed", "Результат registry не подтверждён")))),
                                    }
                                    set_governance_contract_refresh_nonce.update(|value| *value += 1);
                                    on_refresh_detail.run(());
                                    set_governance_submitting.set(false);
                                });
                            })
                        };

                        let on_governance_refresh = {
                            Callback::new(move |_| {
                                set_governance_intent_action.set(None);
                                set_governance_confirmation_action.set(None);
                                set_governance_feedback.set(None);
                                set_governance_contract_refresh_nonce.update(|value| *value += 1);
                                on_refresh_detail.run(());
                            })
                        };
                        view! {
                            <div class="mt-4 space-y-4">
                                <div class="space-y-2">
                                    <div class="flex flex-wrap items-center gap-2">
                                        {module_icon_url.clone().map(|icon_url| {
                                            let module_name = module_name.clone();
                                            view! {
                                                <img
                                                    class="h-10 w-10 rounded-lg border border-border bg-background object-cover"
                                                    src=icon_url
                                                    alt=format!("{} icon", module_name)
                                                />
                                            }
                                        })}
                                        <h4 class="text-lg font-semibold text-card-foreground">{module.name.clone()}</h4>
                                        <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 text-xs font-medium text-muted-foreground">
                                            {format!("v{}", module.latest_version)}
                                        </span>
                                        <span class="inline-flex items-center rounded-full bg-secondary px-2.5 py-0.5 text-xs font-semibold text-secondary-foreground">
                                            {humanize_token(&module.source)}
                                        </span>
                                        <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 text-xs font-medium text-muted-foreground">
                                            {humanize_token(&module.category)}
                                        </span>
                                        <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 text-xs font-medium text-muted-foreground">
                                            {if module.compatible {
                                                tr(locale, "Compatible", "Совместим")
                                            } else {
                                                tr(locale, "Compatibility risk", "Риск совместимости")
                                            }}
                                        </span>
                                        {module.signature_present.then(|| view! {
                                            <span class="inline-flex items-center rounded-full bg-secondary px-2.5 py-0.5 text-xs font-semibold text-secondary-foreground">
                                                {tr(locale, "Signed", "Подписан")}
                                            </span>
                                        })}
                                        {module.installed.then(|| view! {
                                            <span class="inline-flex items-center rounded-full bg-secondary px-2.5 py-0.5 text-xs font-semibold text-secondary-foreground">
                                                {format!(
                                                    "{}{}",
                                                    tr(locale, "Installed", "Установлен"),
                                                    module
                                                        .installed_version
                                                        .as_ref()
                                                        .map(|value| format!(" v{}", value))
                                                        .unwrap_or_default()
                                                )}
                                            </span>
                                        })}
                                        {module.update_available.then(|| view! {
                                            <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 text-xs font-medium text-muted-foreground">
                                                {tr(locale, "Update available", "Доступно обновление")}
                                            </span>
                                        })}
                                    </div>
                                    <Show when=move || !module_tags_for_show.is_empty()>
                                        <div class="flex flex-wrap items-center gap-2 text-xs">
                                            {module_tags.clone().into_iter().map(|tag| {
                                                view! {
                                                    <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 font-medium text-muted-foreground">
                                                        {format!("#{}", tag)}
                                                    </span>
                                                }
                                            }).collect_view()}
                                        </div>
                                    </Show>
                                    <p class="text-sm text-muted-foreground">{module.description.clone()}</p>
                                </div>

                                <div class="flex flex-wrap items-center gap-2 text-xs">
                                    <span class="inline-flex items-center rounded-full bg-secondary px-2.5 py-0.5 font-semibold text-secondary-foreground">
                                        {humanize_token(&module.ownership)}
                                    </span>
                                    <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 font-medium text-muted-foreground">
                                        {humanize_token(&module.trust_level)}
                                    </span>
                                    <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 font-medium text-muted-foreground">
                                        {if primary_here {
                                            tr(locale, "Primary for this admin", "Primary для этой admin-поверхности")
                                        } else if showcase_here {
                                            tr(locale, "Showcase for this admin", "Showcase для этой admin-поверхности")
                                        } else {
                                            tr(locale, "No dedicated UI for this admin", "Для этой admin-поверхности нет выделенного UI")
                                        }}
                                    </span>
                                </div>

                                <div class="grid gap-4 lg:grid-cols-2">
                                    <div class="rounded-lg border border-border bg-background/70 p-4 text-sm">
                                        <p class="text-xs uppercase tracking-wide text-muted-foreground">
                                            {tr(locale, "Package metadata", "Метаданные пакета")}
                                        </p>
                                        <dl class="mt-3 space-y-2">
                                            <div class="flex items-start justify-between gap-3">
                                                <dt class="text-muted-foreground">{tr(locale, "Slug", "Slug")}</dt>
                                                <dd class="font-mono text-right">{module.slug.clone()}</dd>
                                            </div>
                                            <div class="flex items-start justify-between gap-3">
                                                <dt class="text-muted-foreground">{tr(locale, "Crate", "Crate")}</dt>
                                                <dd class="font-mono text-right">{module.crate_name.clone()}</dd>
                                            </div>
                                            <div class="flex items-start justify-between gap-3">
                                                <dt class="text-muted-foreground">{tr(locale, "Publisher", "Издатель")}</dt>
                                                <dd class="text-right">{module.publisher.clone().unwrap_or_else(|| tr(locale, "Workspace / unknown", "Workspace / неизвестно").to_string())}</dd>
                                            </div>
                                            <div class="flex items-start justify-between gap-3">
                                                <dt class="text-muted-foreground">{tr(locale, "RusTok range", "Диапазон RusTok")}</dt>
                                                <dd class="text-right">
                                                    {format!(
                                                        "{}{}",
                                                        module
                                                            .rustok_min_version
                                                            .as_ref()
                                                            .map(|value| format!(">= {}", value))
                                                            .unwrap_or_else(|| tr(locale, "no min", "без min").to_string()),
                                                        module
                                                            .rustok_max_version
                                                            .as_ref()
                                                            .map(|value| format!(", <= {}", value))
                                                            .unwrap_or_else(|| format!(", {}", tr(locale, "no max", "без max")))
                                                    )}
                                                </dd>
                                            </div>
                                            <div class="flex items-start justify-between gap-3">
                                                <dt class="text-muted-foreground">{tr(locale, "Checksum", "Контрольная сумма")}</dt>
                                                <dd class="font-mono text-right">{checksum.unwrap_or_else(|| tr(locale, "Not published", "Не опубликован").to_string())}</dd>
                                            </div>
                                            <div class="flex items-start justify-between gap-3">
                                                <dt class="text-muted-foreground">{tr(locale, "Latest published", "Последняя публикация")}</dt>
                                                <dd class="text-right">
                                                    {latest_release
                                                        .as_ref()
                                                        .map(|version| format!(
                                                            "v{}{}",
                                                            version.version,
                                                            version
                                                                .published_at
                                                                .as_ref()
                                                                .map(|value| format!(" · {}", value))
                                                                .unwrap_or_default()
                                                        ))
                                                        .unwrap_or_else(|| tr(locale, "No active release", "Нет активного релиза").to_string())}
                                                </dd>
                                            </div>
                                        </dl>
                                    </div>

                                    <div class="rounded-lg border border-border bg-background/70 p-4 text-sm">
                                        <p class="text-xs uppercase tracking-wide text-muted-foreground">
                                            {tr(locale, "Surface policy", "Политика поверхностей")}
                                        </p>
                                        <div class="mt-3 space-y-3">
                                            <div class="flex flex-wrap gap-2">
                                                {if module.recommended_admin_surfaces.is_empty() {
                                                    view! {
                                                        <span class="text-xs text-muted-foreground">
                                                            {tr(locale, "No primary admin surface declared.", "Primary admin-поверхность не объявлена.")}
                                                        </span>
                                                    }
                                                        .into_any()
                                                } else {
                                                    module
                                                        .recommended_admin_surfaces
                                                        .clone()
                                                        .into_iter()
                                                        .map(|surface| {
                                                            view! {
                                                                <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 text-xs font-medium text-muted-foreground">
                                                                    {format!("{}: {}", tr(locale, "Primary", "Primary"), humanize_token(&surface))}
                                                                </span>
                                                            }
                                                        })
                                                        .collect_view()
                                                        .into_any()
                                                }}
                                            </div>
                                            <div class="flex flex-wrap gap-2">
                                                {if module.showcase_admin_surfaces.is_empty() {
                                                    view! {
                                                        <span class="text-xs text-muted-foreground">
                                                            {tr(locale, "No showcase admin surface declared.", "Showcase admin-поверхность не объявлена.")}
                                                        </span>
                                                    }
                                                        .into_any()
                                                } else {
                                                    module
                                                        .showcase_admin_surfaces
                                                        .clone()
                                                        .into_iter()
                                                        .map(|surface| {
                                                            view! {
                                                                <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 text-xs font-medium text-muted-foreground">
                                                                    {format!("{}: {}", tr(locale, "Showcase", "Showcase"), humanize_token(&surface))}
                                                                </span>
                                                            }
                                                        })
                                                        .collect_view()
                                                        .into_any()
                                                }}
                                            </div>
                                            <div class="text-xs text-muted-foreground">
                                                {if module.dependencies.is_empty() {
                                                    tr(locale, "No module dependencies declared.", "Зависимости модуля не объявлены.").to_string()
                                                } else {
                                                    format!("{}: {}", tr(locale, "Depends on", "Зависит от"), module.dependencies.join(", "))
                                                }}
                                            </div>
                                        </div>
                                    </div>
                                </div>

                                <div class="rounded-lg border border-border bg-background/70 p-4 text-sm">
                                    <div class="flex flex-wrap items-center gap-2">
                                        <p class="text-xs uppercase tracking-wide text-muted-foreground">
                                            {tr(locale, "Publish lifecycle", "Жизненный цикл публикации")}
                                        </p>
                                        {latest_registry_request.as_ref().map(|request| {
                                            view! {
                                                <span class=registry_request_status_badge_classes(&request.status)>
                                                    {format!("{}: {}", tr(locale, "Request", "Запрос"), humanize_token(&request.status))}
                                                </span>
                                            }
                                        })}
                                        {latest_registry_release.as_ref().map(|release| {
                                            view! {
                                                <span class=registry_request_status_badge_classes(&release.status)>
                                                    {format!("{}: {}", tr(locale, "Release", "Релиз"), humanize_token(&release.status))}
                                                </span>
                                            }
                                        })}
                                        {if latest_registry_request.is_none() && latest_registry_release.is_none() {
                                            view! {
                                                <span class=registry_request_status_badge_classes("info")>
                                                    {tr(locale, "No visible V2 activity", "Активность V2 не видна")}
                                                </span>
                                            }.into_any()
                                        } else {
                                            ().into_any()
                                        }}
                                    </div>
                                    <dl class="mt-3 space-y-2">
                                        <div class="flex items-start justify-between gap-3">
                                            <dt class="text-muted-foreground">{tr(locale, "Owner binding", "Связка владельца")}</dt>
                                            <dd class="text-right">
                                                {registry_owner_binding
                                                    .as_ref()
                                                    .map(|owner| owner.owner.clone())
                                                    .unwrap_or_else(|| tr(locale, "No visible owner binding", "Связка владельца не видна").to_string())}
                                            </dd>
                                        </div>
                                        <div class="flex items-start justify-between gap-3">
                                            <dt class="text-muted-foreground">{tr(locale, "Owner bound by", "Кем привязан владелец")}</dt>
                                            <dd class="text-right">
                                                {registry_owner_binding
                                                    .as_ref()
                                                    .map(|owner| owner.bound_by.clone())
                                                    .unwrap_or_else(|| tr(locale, "No visible owner transfer history", "История привязки владельца не видна").to_string())}
                                            </dd>
                                        </div>
                                        <div class="flex items-start justify-between gap-3">
                                            <dt class="text-muted-foreground">{tr(locale, "Owner updated", "Владелец обновлён")}</dt>
                                            <dd class="text-right">
                                                {registry_owner_binding
                                                    .as_ref()
                                                    .map(|owner| owner.updated_at.clone())
                                                    .unwrap_or_else(|| tr(locale, "No visible owner activity", "Активность владельца не видна").to_string())}
                                            </dd>
                                        </div>
                                        <div class="flex items-start justify-between gap-3">
                                            <dt class="text-muted-foreground">{tr(locale, "Latest request", "Последний запрос")}</dt>
                                            <dd class="text-right">
                                                {latest_registry_request
                                                    .as_ref()
                                                    .map(|request| format!("{} · {}", request.id, humanize_token(&request.status)))
                                                    .unwrap_or_else(|| tr(locale, "No visible publish request", "Заявка на публикацию не видна").to_string())}
                                            </dd>
                                        </div>
                                        <div class="flex items-start justify-between gap-3">
                                            <dt class="text-muted-foreground">{tr(locale, "Request principal", "Принципал запроса")}</dt>
                                            <dd class="text-right">
                                                {latest_registry_request
                                                    .as_ref()
                                                    .map(|request| request.requested_by.clone())
                                                    .unwrap_or_else(|| tr(locale, "Unknown", "Неизвестно").to_string())}
                                            </dd>
                                        </div>
                                        <div class="flex items-start justify-between gap-3">
                                            <dt class="text-muted-foreground">{tr(locale, "Request publisher", "Издатель запроса")}</dt>
                                            <dd class="text-right">
                                                {latest_registry_request
                                                    .as_ref()
                                                    .and_then(|request| request.publisher.clone())
                                                    .unwrap_or_else(|| tr(locale, "Not persisted", "Не сохранён").to_string())}
                                            </dd>
                                        </div>
                                        <div class="flex items-start justify-between gap-3">
                                            <dt class="text-muted-foreground">{tr(locale, "Request updated", "Запрос обновлён")}</dt>
                                            <dd class="text-right">
                                                {latest_registry_request
                                                    .as_ref()
                                                    .map(|request| request.updated_at.clone())
                                                    .unwrap_or_else(|| tr(locale, "No visible request activity", "Активность заявки не видна").to_string())}
                                            </dd>
                                        </div>
                                        <div class="flex items-start justify-between gap-3">
                                            <dt class="text-muted-foreground">{tr(locale, "Latest release state", "Состояние последнего релиза")}</dt>
                                            <dd class="text-right">
                                                {latest_registry_release
                                                    .as_ref()
                                                    .map(|release: &RegistryReleaseLifecycle| format!(
                                                        "v{} · {}{}",
                                                        release.version,
                                                        humanize_token(&release.status),
                                                        if status_eq(&release.status, "yanked") {
                                                            release
                                                                .yanked_at
                                                                .as_ref()
                                                                .map(|value| format!(" · {}", value))
                                                                .unwrap_or_default()
                                                        } else {
                                                            format!(" · {}", release.published_at)
                                                        }
                                                    ))
                                                    .unwrap_or_else(|| tr(locale, "No visible release state", "Состояние релиза не видно").to_string())}
                                            </dd>
                                        </div>
                                    </dl>
                                    <p class="mt-3 text-xs text-muted-foreground">{governance_hint}</p>
                                    <Show when=move || show_validation_summary>
                                        <div class="mt-3 space-y-2">
                                            <p class="text-xs uppercase tracking-wide text-muted-foreground">
                                                {tr(locale, "Validation summary", "Сводка валидации")}
                                            </p>
                                            <div class="flex flex-wrap gap-2 text-xs">
                                                {validation_outcome_summary.as_ref().map(|outcome| {
                                                    view! {
                                                        <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 font-medium text-muted-foreground">
                                                            {format!("{}: {}", tr(locale, "Outcome", "Итог"), outcome)}
                                                        </span>
                                                    }
                                                })}
                                                <Show when=move || review_ready>
                                                    <span class="inline-flex items-center rounded-full bg-secondary px-2.5 py-0.5 text-xs font-semibold text-secondary-foreground">
                                                        {tr(locale, "Ready for review", "Готов к review")}
                                                    </span>
                                                </Show>
                                                <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 font-medium text-muted-foreground">
                                                    {format!("{}: {}", tr(locale, "Warnings", "Предупреждения"), validation_warning_items.len())}
                                                </span>
                                                <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 font-medium text-muted-foreground">
                                                    {format!("{}: {}", tr(locale, "Errors", "Ошибки"), validation_error_items.len())}
                                                </span>
                                                {latest_validation_event_summary.as_ref().map(|(title, _, created_at, _)| {
                                                    view! {
                                                        <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 font-medium text-muted-foreground">
                                                            {format!("{}: {} · {}", tr(locale, "Last event", "Последнее событие"), title, created_at)}
                                                        </span>
                                                    }
                                                })}
                                            </div>
                                            {latest_validation_event_summary.as_ref().map(|(title, summary, created_at, actor)| {
                                                view! {
                                                    <div class="rounded-lg border border-border bg-background px-3 py-2 text-xs text-muted-foreground">
                                                        <p class="font-medium text-card-foreground">{title.clone()}</p>
                                                        <p class="mt-1">{summary.clone()}</p>
                                                        <p class="mt-1 text-[11px] text-muted-foreground">
                                                            {format!("{}: {} · {}", tr(locale, "Principal", "Принципал"), actor, created_at)}
                                                        </p>
                                                    </div>
                                                }
                                            })}
                                            {latest_validation_job_summary.as_ref().map(|(title, summary, created_at, actor, context_lines)| {
                                                let has_context_lines = !context_lines.is_empty();
                                                let context_lines_for_show = StoredValue::new(context_lines.clone());
                                                view! {
                                                    <div class="rounded-lg border border-border bg-background px-3 py-2 text-xs text-muted-foreground">
                                                        <div class="flex flex-wrap items-start justify-between gap-2">
                                                            <div class="space-y-1">
                                                                <span class=validation_feedback_badge_classes(
                                                                    if title.contains("failed") || title.contains("Failed") {
                                                                        "failed"
                                                                    } else if title.contains("succeeded") || title.contains("Succeeded") {
                                                                        "succeeded"
                                                                    } else {
                                                                        "running"
                                                                    }
                                                                )>
                                                                    {tr(locale, "Validation job trace", "Validation job trace")}
                                                                </span>
                                                                <p class="font-medium text-card-foreground">{title.clone()}</p>
                                                            </div>
                                                            <span class="text-[11px] text-muted-foreground">{created_at.clone()}</span>
                                                        </div>
                                                        <p class="mt-1">{summary.clone()}</p>
                                                        <Show when=move || has_context_lines>
                                                            <div class="mt-2 flex flex-wrap gap-2">
                                                                {context_lines_for_show.get_value().into_iter().map(|line| {
                                                                    view! {
                                                                        <span class="inline-flex items-center rounded-full border border-border/70 bg-background/80 px-2 py-1 text-[11px] text-muted-foreground">
                                                                            {line}
                                                                        </span>
                                                                    }
                                                                }).collect_view()}
                                                            </div>
                                                        </Show>
                                                        <p class="mt-2 text-[11px] text-muted-foreground">
                                                            {format!("{}: {}", tr(locale, "Principal", "Принципал"), actor)}
                                                        </p>
                                                    </div>
                                                }
                                            })}
                                            <Show when=move || has_automated_check_items>
                                                <div class="rounded-lg border border-border bg-background px-3 py-2 text-xs text-muted-foreground">
                                                    <p class="font-medium text-card-foreground">
                                                        {tr(locale, "Automated checks", "Automated checks")}
                                                    </p>
                                                    <div class="mt-2 space-y-2">
                                                        {automated_check_items_for_show.get_value().into_iter().map(|check| {
                                                            view! {
                                                                <div class="rounded border border-border/70 bg-background/80 px-2 py-2">
                                                                    <div class="flex flex-wrap items-center justify-between gap-2">
                                                                        <span class="font-medium text-card-foreground">
                                                                            {automated_check_label(&check.key, locale)}
                                                                        </span>
                                                                        <span class=validation_feedback_badge_classes(&check.status)>
                                                                            {humanize_token(&check.status)}
                                                                        </span>
                                                                    </div>
                                                                    {check.detail.map(|detail| {
                                                                        view! { <p class="mt-1">{detail}</p> }
                                                                    })}
                                                                </div>
                                                            }
                                                        }).collect_view()}
                                                    </div>
                                                </div>
                                            </Show>
                                            <Show when=move || has_validation_warnings>
                                                <div class="rounded-lg border border-amber-300 bg-amber-50 px-3 py-2 text-xs text-amber-900">
                                                    <p class="font-medium">{tr(locale, "Warnings", "Предупреждения")}</p>
                                                    <div class="mt-2 space-y-1">
                                                        {validation_warning_items_for_show.get_value().into_iter().map(|warning| {
                                                            view! { <p>{warning}</p> }
                                                        }).collect_view()}
                                                    </div>
                                                </div>
                                            </Show>
                                            <Show when=move || has_validation_errors>
                                                <div class="rounded-lg border border-red-300 bg-red-50 px-3 py-2 text-xs text-red-700">
                                                    <p class="font-medium">{tr(locale, "Errors", "Ошибки")}</p>
                                                    <div class="mt-2 space-y-1">
                                                        {validation_error_items_for_show.get_value().into_iter().map(|error| {
                                                            view! { <p>{error}</p> }
                                                        }).collect_view()}
                                                    </div>
                                                </div>
                                            </Show>
                                            {validation_rejection_reason.as_ref().map(|reason| {
                                                view! {
                                                    <div class="rounded-lg border border-red-300 bg-red-50 px-3 py-2 text-xs text-red-700">
                                                        <p class="font-medium">{tr(locale, "Rejection reason", "Причина отклонения")}</p>
                                                        <p class="mt-2">{reason.clone()}</p>
                                                    </div>
                                                }
                                            })}
                                        </div>
                                    </Show>
                                    <Show when=move || show_validation_stages>
                                        <div class="mt-3 space-y-2">
                                            <p class="text-xs uppercase tracking-wide text-muted-foreground">
                                                {tr(locale, "Validation stages", "Validation stages")}
                                            </p>
                                            {validation_stage_summary.as_ref().map(|summary| {
                                                view! {
                                                    <div class="rounded-lg border border-border bg-background px-3 py-2 text-xs text-muted-foreground">
                                                        {summary.clone()}
                                                    </div>
                                                }
                                            })}
                                            {validation_stages_for_show.get_value().into_iter().map(|stage| {
                                                let stage_status = stage.status.clone();
                                                let stage_history =
                                                    validation_stage_recent_history(
                                                        &recent_governance_events_for_show.get_value(),
                                                        &stage.key,
                                                        3,
                                                    );
                                                let has_stage_history = !stage_history.is_empty();
                                                let stage_history_for_show =
                                                    StoredValue::new(stage_history.clone());
                                                view! {
                                                    <div class="rounded-lg border border-border bg-background px-3 py-2 text-xs text-muted-foreground">
                                                        <div class="flex flex-wrap items-center justify-between gap-3">
                                                            <span class="font-medium text-card-foreground">
                                                                {follow_up_gate_label(&stage.key, locale)}
                                                            </span>
                                                            <span class=registry_request_status_badge_classes(&stage_status)>
                                                                {humanize_token(&stage.status)}
                                                            </span>
                                                        </div>
                                                        <p class="mt-1">{stage.detail.clone()}</p>
                                                        <p class="mt-1 text-[11px] text-muted-foreground">
                                                            {format!("{}: {}", tr(locale, "Attempt", "Попытка"), stage.attempt_number)}
                                                        </p>
                                                        {stage.started_at.as_ref().map(|started_at| {
                                                            view! {
                                                                <p class="mt-1 text-[11px] text-muted-foreground">
                                                                    {format!("{}: {}", tr(locale, "Started", "Начато"), started_at)}
                                                                </p>
                                                            }
                                                        })}
                                                        {stage.finished_at.as_ref().map(|finished_at| {
                                                            view! {
                                                                <p class="mt-1 text-[11px] text-muted-foreground">
                                                                    {format!("{}: {}", tr(locale, "Finished", "Завершено"), finished_at)}
                                                                </p>
                                                            }
                                                        })}
                                                        <p class="mt-1 text-[11px] text-muted-foreground">
                                                            {format!("{}: {}", tr(locale, "Updated", "Обновлено"), stage.updated_at)}
                                                        </p>
                                                        <Show when=move || has_stage_history>
                                                            <div class="mt-2 space-y-2 border-t border-border/70 pt-2">
                                                                <p class="text-[11px] uppercase tracking-wide text-muted-foreground">
                                                                    {tr(locale, "Recent stage history", "Недавняя история этапа")}
                                                                </p>
                                                                {stage_history_for_show.get_value().into_iter().map(|event| {
                                                                    let title = governance_event_title(&event.event_type, locale);
                                                                    let summary = governance_event_summary(&event, locale);
                                                                    view! {
                                                                        <div class="rounded border border-border/70 bg-background/80 px-2 py-2 text-[11px] text-muted-foreground">
                                                                            <p class="font-medium text-card-foreground">{title}</p>
                                                                            <p class="mt-1">{summary}</p>
                                                                            <p class="mt-1 text-[10px] text-muted-foreground">
                                                                                {format!("{} · {}", event.actor, event.created_at)}
                                                                            </p>
                                                                        </div>
                                                                    }
                                                                }).collect_view()}
                                                            </div>
                                                        </Show>
                                                    </div>
                                                }
                                            }).collect_view()}
                                        </div>
                                    </Show>
                                    <Show when=move || show_follow_up_gates>
                                        <div class="mt-3 space-y-2">
                                            <p class="text-xs uppercase tracking-wide text-muted-foreground">
                                                {tr(locale, "Follow-up gates", "Follow-up gates")}
                                            </p>
                                            {follow_up_gate_summary.as_ref().map(|summary| {
                                                view! {
                                                    <div class="rounded-lg border border-border bg-background px-3 py-2 text-xs text-muted-foreground">
                                                        {summary.clone()}
                                                    </div>
                                                }
                                            })}
                                            {follow_up_gates_for_show.get_value().into_iter().map(|gate| {
                                                let gate_status = gate.status.clone();
                                                view! {
                                                    <div class="rounded-lg border border-border bg-background px-3 py-2 text-xs text-muted-foreground">
                                                        <div class="flex flex-wrap items-center justify-between gap-3">
                                                            <span class="font-medium text-card-foreground">
                                                                {follow_up_gate_label(&gate.key, locale)}
                                                            </span>
                                                            <span class=registry_request_status_badge_classes(&gate_status)>
                                                                {humanize_token(&gate.status)}
                                                            </span>
                                                        </div>
                                                        <p class="mt-1">{gate.detail}</p>
                                                        <p class="mt-1 text-[11px] text-muted-foreground">
                                                            {format!("{}: {}", tr(locale, "Updated", "Обновлено"), gate.updated_at)}
                                                        </p>
                                                    </div>
                                                }
                                            }).collect_view()}
                                        </div>
                                    </Show>
                                    <Show when=move || !review_policy_lines_for_show.is_empty()>
                                        <div class="mt-3 space-y-2">
                                            <p class="text-xs uppercase tracking-wide text-muted-foreground">
                                                {tr(locale, "Moderation policy", "Политика модерации")}
                                            </p>
                                            {review_policy_lines.clone().into_iter().map(|line| {
                                                view! {
                                                    <div class="rounded-lg border border-border bg-background px-3 py-2 text-xs text-muted-foreground">
                                                        {line}
                                                    </div>
                                                }
                                            }).collect_view()}
                                        </div>
                                    </Show>
                                    <Show when=move || !next_action_lines_for_show.is_empty()>
                                        <div class="mt-3 space-y-2">
                                            <p class="text-xs uppercase tracking-wide text-muted-foreground">
                                                {tr(locale, "Next actions", "Следующие действия")}
                                            </p>
                                            {next_action_lines.clone().into_iter().map(|line| {
                                                view! {
                                                    <div class="rounded-lg border border-border bg-background px-3 py-2 text-xs text-muted-foreground">
                                                        {line}
                                                    </div>
                                                }
                                            }).collect_view()}
                                        </div>
                                    </Show>
                                    <Show when=move || !operator_command_lines_for_show.is_empty()>
                                        <div class="mt-3 space-y-2">
                                            <p class="text-xs uppercase tracking-wide text-muted-foreground">
                                                {tr(locale, "Operator commands", "Команды оператора")}
                                            </p>
                                            {operator_command_lines.clone().into_iter().map(|line| {
                                                let copy_label = tr(locale, "Copy", "Копировать");
                                                let line_for_copy = line.clone();
                                                view! {
                                                    <div class="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-border bg-background px-3 py-2 text-xs text-card-foreground">
                                                        <code class="font-mono break-all">{line}</code>
                                                        <Button
                                                            class="h-7 px-3 py-1 text-xs"
                                                            on_click=Callback::new(move |_| copy_text_to_clipboard(&line_for_copy))
                                                        >
                                                            {copy_label}
                                                        </Button>
                                                    </div>
                                                }
                                            }).collect_view()}
                                        </div>
                                    </Show>
                                    <Show when=move || !live_api_action_lines_for_show.is_empty()>
                                        <div class="mt-3 space-y-2">
                                            <p class="text-xs uppercase tracking-wide text-muted-foreground">
                                                {tr(locale, "Live API actions", "Live API-действия")}
                                            </p>
                                            {live_api_action_lines.clone().into_iter().map(|item| {
                                                let copy_label = tr(locale, "Copy", "Копировать");
                                                let copy_curl_label = tr(locale, "Copy cURL", "Копировать cURL");
                                                let copy_xtask_label = tr(locale, "Copy xtask", "Копировать xtask");
                                                let line_for_copy = item.endpoint.clone();
                                                let curl_snippet = curl_snippet_for_live_api_action(&item);
                                                let curl_for_copy = curl_snippet.clone();
                                                let xtask_for_copy = item.xtask_hint.clone();
                                                let authority_label = tr(locale, "Allowed actor", "Кто может вызывать");
                                                let body_label = tr(locale, "Request body", "Тело запроса");
                                                let headers_label = tr(locale, "Headers", "Заголовки");
                                                let curl_label = tr(locale, "cURL", "cURL");
                                                let xtask_label = tr(locale, "xtask", "xtask");
                                                let action_kind_label = if item.write_path {
                                                    tr(locale, "Write-path", "Write-path")
                                                } else {
                                                    tr(locale, "Read-only", "Read-only")
                                                };
                                                view! {
                                                    <div class="rounded-lg border border-border bg-background px-3 py-2 text-xs text-card-foreground">
                                                        <div class="flex flex-wrap items-center justify-between gap-3">
                                                            <div class="flex min-w-0 flex-1 flex-wrap items-center gap-2">
                                                                <code class="font-mono break-all">{item.endpoint.clone()}</code>
                                                                <span class=if item.write_path {
                                                                    "inline-flex items-center rounded-full border border-amber-300 bg-amber-50 px-2 py-0.5 text-[11px] font-semibold text-amber-700"
                                                                } else {
                                                                    "inline-flex items-center rounded-full border border-border px-2 py-0.5 text-[11px] font-semibold text-muted-foreground"
                                                                }>
                                                                    {action_kind_label}
                                                                </span>
                                                            </div>
                                                            <Button
                                                                class="h-7 px-3 py-1 text-xs"
                                                                on_click=Callback::new(move |_| copy_text_to_clipboard(&line_for_copy))
                                                            >
                                                                {copy_label}
                                                            </Button>
                                                            {curl_for_copy.as_ref().map(|snippet| {
                                                                let snippet = snippet.clone();
                                                                view! {
                                                                    <Button
                                                                        class="h-7 px-3 py-1 text-xs"
                                                                        on_click=Callback::new(move |_| copy_text_to_clipboard(&snippet))
                                                                    >
                                                                        {copy_curl_label}
                                                                    </Button>
                                                                }
                                                            })}
                                                            {xtask_for_copy.as_ref().map(|snippet| {
                                                                let snippet = snippet.clone();
                                                                view! {
                                                                    <Button
                                                                        class="h-7 px-3 py-1 text-xs"
                                                                        on_click=Callback::new(move |_| copy_text_to_clipboard(&snippet))
                                                                    >
                                                                        {copy_xtask_label}
                                                                    </Button>
                                                                }
                                                            })}
                                                        </div>
                                                        <p class="mt-2 text-xs text-muted-foreground">
                                                            {format!("{}: {}", authority_label, item.authority)}
                                                        </p>
                                                        {item.note.map(|note| {
                                                            view! {
                                                                <p class="mt-1 text-xs text-muted-foreground">{note}</p>
                                                            }
                                                        })}
                                                        {item.body_hint.map(|body_hint| {
                                                            view! {
                                                                <div class="mt-2">
                                                                    <p class="text-xs text-muted-foreground">{body_label}</p>
                                                                    <code class="mt-1 block rounded-md border border-border bg-background/80 px-2 py-1 font-mono text-[11px] break-all text-muted-foreground">
                                                                        {body_hint}
                                                                    </code>
                                                                </div>
                                                            }
                                                        })}
                                                        {item.header_hint.map(|header_hint| {
                                                            view! {
                                                                <div class="mt-2">
                                                                    <p class="text-xs text-muted-foreground">{headers_label}</p>
                                                                    <code class="mt-1 block whitespace-pre-wrap rounded-md border border-border bg-background/80 px-2 py-1 font-mono text-[11px] break-all text-muted-foreground">
                                                                        {header_hint}
                                                                    </code>
                                                                </div>
                                                            }
                                                        })}
                                                        {item.xtask_hint.map(|xtask_hint| {
                                                            view! {
                                                                <div class="mt-2">
                                                                    <p class="text-xs text-muted-foreground">{xtask_label}</p>
                                                                    <code class="mt-1 block whitespace-pre-wrap rounded-md border border-border bg-background/80 px-2 py-1 font-mono text-[11px] break-all text-muted-foreground">
                                                                        {xtask_hint}
                                                                    </code>
                                                                </div>
                                                            }
                                                        })}
                                                        {curl_snippet.map(|snippet| {
                                                            view! {
                                                                <div class="mt-2">
                                                                    <p class="text-xs text-muted-foreground">{curl_label}</p>
                                                                    <code class="mt-1 block whitespace-pre-wrap rounded-md border border-border bg-background/80 px-2 py-1 font-mono text-[11px] break-all text-muted-foreground">
                                                                        {snippet}
                                                                    </code>
                                                                </div>
                                                            }
                                                        })}
                                                    </div>
                                                }
                                            }).collect_view()}
                                        </div>
                                    </Show>
                                    <Show when=move || show_interactive_governance_form>
                                        <GovernanceForm
                                            locale=locale
                                            governance_dry_run=governance_dry_run.into()
                                            set_governance_dry_run=set_governance_dry_run
                                            governance_status_contract=governance_status_contract.into()
                                            governance_status_contract_loading=governance_status_contract_loading.into()
                                            governance_status_contract_error=governance_status_contract_error.into()
                                            has_request_status_contract=has_request_status_contract
                                            governance_new_owner_user_id=governance_new_owner_user_id.into()
                                            set_governance_new_owner_user_id=set_governance_new_owner_user_id
                                            governance_reason_code=governance_reason_code.into()
                                            set_governance_reason_code=set_governance_reason_code
                                            governance_reason=governance_reason.into()
                                            set_governance_reason=set_governance_reason
                                            governance_intent_action=governance_intent_action.into()
                                            governance_actions_for_form=governance_actions_for_form.into()
                                            governance_submitting=governance_submitting.into()
                                            governance_confirmation_action=governance_confirmation_action.into()
                                            set_governance_confirmation_action=set_governance_confirmation_action
                                            governance_feedback=governance_feedback.into()
                                            set_governance_feedback=set_governance_feedback
                                            governance_error=governance_error.into()
                                            governance_result=governance_result.into()
                                            on_validate=on_validate_request
                                            on_approve=on_approve_request
                                            on_request_changes=on_request_changes_request
                                            on_hold=on_hold_request
                                            on_resume=on_resume_request
                                            on_reject=on_reject_request
                                            on_transfer_owner=on_transfer_owner
                                            on_yank_release=on_yank_release
                                            on_unyank_release=on_unyank_release
                                            on_refresh=on_governance_refresh
                                        />
                                    </Show>
                                    <Show when=move || !lifecycle_note_lines_for_show.is_empty()>
                                        <div class="mt-3 space-y-2">
                                            {lifecycle_note_lines.clone().into_iter().map(|line| {
                                                view! {
                                                    <div class="rounded-lg border border-border bg-background px-3 py-2 text-xs text-muted-foreground">
                                                        {line}
                                                    </div>
                                                }
                                            }).collect_view()}
                                        </div>
                                    </Show>
                                    <Show when=move || !recent_governance_events_for_show.get_value().is_empty()>
                                        <Show when=move || !recent_moderation_history_for_show.get_value().is_empty()>
                                            <div class="mt-4 space-y-2">
                                                <p class="text-xs uppercase tracking-wide text-muted-foreground">
                                                    {tr(locale, "Moderation history", "Moderation history")}
                                                </p>
                                                {recent_moderation_history_for_show.get_value().into_iter().map(|event| {
                                                    let title = governance_event_title(&event.event_type, locale);
                                                    let summary = governance_event_summary(&event, locale);
                                                    let actor = event.actor.clone();
                                                    let created_at = event.created_at.clone();
                                                    let context_lines =
                                                        moderation_history_context_lines(&event, locale);
                                                    let has_context_lines = !context_lines.is_empty();
                                                    let context_lines_for_show =
                                                        StoredValue::new(context_lines.clone());
                                                    view! {
                                                        <div class="rounded-lg border border-border bg-background px-3 py-3 text-sm">
                                                            <div class="flex flex-wrap items-start justify-between gap-2">
                                                                <div class="space-y-1">
                                                                    <span class=registry_request_status_badge_classes(
                                                                        moderation_history_badge_status(&event.event_type)
                                                                    )>
                                                                        {moderation_history_badge_label(&event.event_type, locale)}
                                                                    </span>
                                                                    <p class="font-medium text-card-foreground">{title}</p>
                                                                </div>
                                                                <span class="text-xs text-muted-foreground">{created_at}</span>
                                                            </div>
                                                            <p class="mt-2 text-sm text-muted-foreground">{summary}</p>
                                                            <Show when=move || has_context_lines>
                                                                <div class="mt-2 flex flex-wrap gap-2 text-xs text-muted-foreground">
                                                                    {context_lines_for_show.get_value().into_iter().map(|line| {
                                                                        view! {
                                                                            <span class="inline-flex items-center rounded-full border border-border/70 bg-background/80 px-2 py-1">
                                                                                {line}
                                                                            </span>
                                                                        }
                                                                    }).collect_view()}
                                                                </div>
                                                            </Show>
                                                            <p class="mt-2 text-xs text-muted-foreground">
                                                                {format!("{}: {}", tr(locale, "Principal", "Принципал"), actor)}
                                                            </p>
                                                        </div>
                                                    }
                                                }).collect_view()}
                                            </div>
                                        </Show>
                                        <div class="mt-4 space-y-2">
                                            <p class="text-xs uppercase tracking-wide text-muted-foreground">
                                                {tr(locale, "Audit trail", "Аудит-след")}
                                            </p>
                                            {recent_governance_events_for_show.get_value().into_iter().map(|event| {
                                                let title = governance_event_title(&event.event_type, locale);
                                                let summary = governance_event_summary(&event, locale);
                                                let actor = event.actor.clone();
                                                let created_at = event.created_at.clone();
                                                let publisher = event.publisher.clone();
                                                view! {
                                                    <div class="rounded-lg border border-border bg-background px-3 py-3 text-sm">
                                                        <div class="flex flex-wrap items-center justify-between gap-2">
                                                            <p class="font-medium text-card-foreground">{title}</p>
                                                            <span class="text-xs text-muted-foreground">{created_at}</span>
                                                        </div>
                                                        <p class="mt-2 text-sm text-muted-foreground">{summary}</p>
                                                        <div class="mt-2 flex flex-wrap gap-x-4 gap-y-1 text-xs text-muted-foreground">
                                                            <span>{format!("{}: {}", tr(locale, "Principal", "Принципал"), actor)}</span>
                                                            {publisher.map(|publisher| {
                                                                view! {
                                                                    <span>{format!("{}: {}", tr(locale, "Publisher", "Издатель"), publisher)}</span>
                                                                }
                                                            })}
                                                        </div>
                                                    </div>
                                                }
                                            }).collect_view()}
                                        </div>
                                    </Show>
                                </div>

                                <Show when=move || !metadata_checklist_for_show.is_empty()>
                                    <MetadataChecklistView
                                        locale=locale
                                        module_source=module.source.clone()
                                        metadata_checklist=metadata_checklist.clone()
                                        metadata_required_issues=metadata_required_issues
                                        metadata_recommended_gaps=metadata_recommended_gaps
                                        metadata_ready_count=metadata_ready_count
                                    />
                                </Show>
                                {if has_marketplace_visuals {
                                    view! {
                                        <div class="rounded-lg border border-border bg-background/70 p-4">
                                            <p class="text-xs uppercase tracking-wide text-muted-foreground">
                                                {tr(locale, "Marketplace visuals", "Визуалы marketplace")}
                                            </p>
                                            <div class="mt-3 space-y-3">
                                                {module_banner_url_for_body.clone().map(|banner_url| {
                                                    let module_name = module_name.clone();
                                                    view! {
                                                        <div class="space-y-2">
                                                            <p class="text-xs text-muted-foreground">{tr(locale, "Banner", "Баннер")}</p>
                                                            <img
                                                                class="max-h-48 w-full rounded-lg border border-border object-cover"
                                                                src=banner_url
                                                                alt=format!("{} banner", module_name)
                                                            />
                                                        </div>
                                                    }
                                                })}
                                                {if has_marketplace_screenshots {
                                                    view! {
                                                        <div class="space-y-2">
                                                            <p class="text-xs text-muted-foreground">{tr(locale, "Screenshots", "Скриншоты")}</p>
                                                            <div class="grid gap-3 md:grid-cols-2 xl:grid-cols-3">
                                                                {module_screenshots_for_body.clone().into_iter().map(|screenshot_url| {
                                                                    let module_name = module_name.clone();
                                                                    view! {
                                                                        <img
                                                                            class="h-32 w-full rounded-lg border border-border object-cover"
                                                                            src=screenshot_url
                                                                            alt=format!("{} screenshot", module_name)
                                                                        />
                                                                    }
                                                                }).collect_view()}
                                                            </div>
                                                        </div>
                                                    }.into_any()
                                                } else {
                                                    ().into_any()
                                                }}
                                            </div>
                                        </div>
                                    }.into_any()
                                } else {
                                    ().into_any()
                                }}

                                <div class="rounded-lg border border-border bg-background/70 p-4">
                                    <div class="flex flex-col gap-3 md:flex-row md:items-start md:justify-between">
                                        <div class="space-y-1">
                                            <p class="text-xs uppercase tracking-wide text-muted-foreground">
                                                {tr(locale, "Tenant settings", "Настройки tenant")}
                                            </p>
                                            <p class="text-sm text-muted-foreground">
                                                {if settings_form_supported.get() {
                                                    tr(locale, "This module exposes schema-driven tenant settings from rustok-module.toml.", "This module exposes schema-driven tenant settings from rustok-module.toml.")
                                                } else if settings_hide_raw.get() {
                                                    tr(locale, "Enable the corresponding modules to edit their settings.", "Чтобы изменить эти настройки, включите соответствующие модули.")
                                                } else if settings_editable.get() {
                                                    tr(locale, "Persist raw JSON settings for the current tenant. The payload is stored in tenant_modules.settings.", "Сохраняйте raw JSON-настройки для текущего tenant. Payload хранится в tenant_modules.settings.")
                                                } else {
                                                    tr(locale, "Enable this module for the current tenant before saving settings.", "Включите этот модуль для текущего tenant перед сохранением настроек.")
                                                }}
                                            </p>
                                        </div>
                                        <button
                                            type="button"
                                            class="inline-flex items-center justify-center rounded-md bg-primary px-3 py-2 text-sm font-medium text-primary-foreground transition-colors hover:bg-primary/90 disabled:pointer-events-none disabled:opacity-50"
                                            disabled=move || !settings_editable.get() || settings_saving.get()
                                            on:click=move |_| on_save_settings.run(())
                                        >
                                            {move || if settings_saving.get() { tr(locale, "Saving...", "Сохранение...") } else { tr(locale, "Save settings", "Сохранить настройки") }}
                                        </button>
                                    </div>
                                    <Show when=move || settings_draft_conflict.get()>
                                        <div class="mt-3 space-y-2 text-sm text-destructive" role="alert">
                                            <p>{crate::i18n::t(Some(locale.as_str()), "modules.settings.draft_conflict", "Settings or their schema changed. Your draft is preserved but cannot be saved against the new snapshot.")}</p>
                                            <button type="button" class="inline-flex items-center justify-center rounded-md border border-border bg-background px-3 py-2 text-sm font-medium text-foreground disabled:opacity-50" disabled=move || settings_saving.get() || loading.get() on:click=move |_| on_discard_settings_draft.run(())>
                                                {crate::i18n::t(Some(locale.as_str()), "modules.settings.discard_draft", "Discard draft and load current settings")}
                                            </button>
                                        </div>
                                    </Show>
                                    <Show when=move || settings_snapshot_invalid.get()>
                                        <p class="mt-3 text-sm text-destructive" role="alert">
                                            {crate::i18n::t(Some(locale.as_str()), "modules.settings.snapshot_invalid", "The stored settings cannot be safely edited. Refresh or repair the settings snapshot.")}
                                        </p>
                                    </Show>
                                    <div class="mt-3 flex flex-wrap items-center gap-2 text-xs">
                                        <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 font-medium text-muted-foreground">
                                            {move || match tenant_module_for_body.get_value().as_ref() {
                                                Some(module) if module.enabled => tr(locale, "Tenant-enabled", "Включён для tenant").to_string(),
                                                Some(_) => tr(locale, "Tenant-disabled", "Выключен для tenant").to_string(),
                                                None if settings_editable.get() => tr(locale, "No tenant override yet", "Переопределения tenant пока нет").to_string(),
                                                None => tr(locale, "Unavailable until enabled", "Недоступно до включения").to_string(),
                                            }}
                                        </span>
                                        <Show when=move || settings_form_supported.get() && !settings_schema_for_body.get_value().is_empty()>
                                            <span class="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 font-medium text-muted-foreground">
                                                {format!(
                                                    "{} {}",
                                                    settings_schema_for_body.get_value().len(),
                                                    tr(locale, "fields", "полей")
                                                )}
                                            </span>
                                        </Show>
                                    </div>
                                    <Show
                                        when=move || settings_form_supported.get() && !settings_schema_for_body.get_value().is_empty()
                                        fallback=move || if settings_hide_raw.get() {
                                            view! {
                                                <p class="mt-3 text-sm text-muted-foreground">
                                                    {tr(locale, "Some settings require their corresponding modules to be enabled.", "Некоторые настройки доступны только при включении соответствующих модулей.")}
                                                </p>
                                            }.into_any()
                                        } else { view! {
                                            <textarea
                                                class="mt-3 min-h-48 w-full rounded-lg border border-border bg-background px-3 py-3 font-mono text-sm text-card-foreground shadow-sm outline-none transition focus:border-primary focus:ring-2 focus:ring-primary/20 disabled:cursor-not-allowed disabled:opacity-70"
                                                prop:value=move || settings_draft.get()
                                                disabled=move || !settings_editable.get() || settings_saving.get()
                                                on:input=move |event| on_settings_input.run(event_target_value(&event))
                                            ></textarea>
                                        }.into_any() }
                                    >
                                        <div class="mt-4 grid gap-4 md:grid-cols-2">
                                            {move || {
                                                settings_schema_for_body
                                                    .get_value()
                                                    .into_iter()
                                                    .map(|field| {
                                                        let field_key = field.key.clone();
                                                        let field_label = humanize_setting_key(&field.key);
                                                        let field_hint = setting_field_hint(&field, locale);
                                                        let field_description = field.description.clone();
                                                        let field_type = field.value_type.clone();
                                                        let field_options = field.options.clone();
                                                        let value_for_text = {
                                                            let field_key = field_key.clone();
                                                            move || {
                                                                settings_form_draft
                                                                    .get()
                                                                    .get(&field_key)
                                                                    .cloned()
                                                                    .unwrap_or_default()
                                                            }
                                                        };
                                                        let disabled = Signal::derive(move || {
                                                            !settings_editable.get() || settings_saving.get()
                                                        });

                                                        view! {
                                                            <div class="space-y-2 rounded-lg border border-border bg-background px-4 py-3">
                                                                <div class="space-y-1">
                                                                    <div class="flex flex-wrap items-center gap-2">
                                                                        <label class="text-sm font-medium text-card-foreground">
                                                                            {field_label}
                                                                        </label>
                                                                        <span class="inline-flex items-center rounded-full border border-border px-2 py-0.5 text-[11px] font-medium text-muted-foreground">
                                                                            {field.value_type.clone()}
                                                                        </span>
                                                                    </div>
                                                                    {field_description.map(|description| view! {
                                                                        <p class="text-xs text-muted-foreground">{description}</p>
                                                                    })}
                                                                    {field_hint.map(|hint| view! {
                                                                        <p class="text-[11px] text-muted-foreground">{hint}</p>
                                                                    })}
                                                                </div>

                                                                {match field_type.as_str() {
                                                                    "object" if selected_slug_for_body.get_value() == "commerce" && field_key == "storefront_shop_urls" => {
                                                                        let key = field_key.clone();
                                                                        view! {
                                                                            <LocalizedShopUrlsEditor
                                                                                locale
                                                                                value=Signal::derive(value_for_text)
                                                                                disabled
                                                                                on_input=Callback::new(move |next| on_settings_field_input.run((key.clone(), next)))
                                                                            />
                                                                        }.into_any()
                                                                    }
                                                                    "boolean" => {
                                                                        if !field_options.is_empty() {
                                                                            let field_key_for_select = field_key.clone();
                                                                            let field_type_for_select = field_type.clone();
                                                                            let options_for_select = field_options.clone();
                                                                            view! {
                                                                                <select
                                                                                    class="w-full rounded-md border border-border bg-background px-3 py-2 text-sm text-card-foreground shadow-sm outline-none transition focus:border-primary focus:ring-2 focus:ring-primary/20 disabled:cursor-not-allowed disabled:opacity-70"
                                                                                    prop:value=value_for_text
                                                                                    disabled=move || disabled.get()
                                                                                    on:change=move |event| {
                                                                                        on_settings_field_input.run((
                                                                                            field_key_for_select.clone(),
                                                                                            event_target_value(&event),
                                                                                        ))
                                                                                    }
                                                                                >
                                                                                    {options_for_select.into_iter().map(|option| {
                                                                                        let option_value = setting_option_draft_value(&field_type_for_select, &option);
                                                                                        let option_label = setting_option_label(&option);
                                                                                        view! {
                                                                                            <option value=option_value>{option_label}</option>
                                                                                        }
                                                                                    }).collect_view()}
                                                                                </select>
                                                                            }.into_any()
                                                                        } else {
                                                                            let field_key_for_toggle = field_key.clone();
                                                                            view! {
                                                                                <label class="inline-flex items-center gap-3 text-sm text-card-foreground">
                                                                                    <input
                                                                                        type="checkbox"
                                                                                        class="h-4 w-4 rounded border-border text-primary focus:ring-primary/20"
                                                                                        prop:checked=move || value_for_text() == "true"
                                                                                        disabled=move || disabled.get()
                                                                                        on:change=move |event| {
                                                                                            on_settings_field_input.run((
                                                                                                field_key_for_toggle.clone(),
                                                                                                if event_target_checked(&event) {
                                                                                                    "true".to_string()
                                                                                                } else {
                                                                                                    "false".to_string()
                                                                                                },
                                                                                            ))
                                                                                        }
                                                                                    />
                                                                                    <span>{tr(locale, "Enabled", "Включено")}</span>
                                                                                </label>
                                                                            }.into_any()
                                                                        }
                                                                    }
                                                                    "integer" | "number" => {
                                                                        if !field_options.is_empty() {
                                                                            let field_key_for_select = field_key.clone();
                                                                            let field_type_for_select = field_type.clone();
                                                                            let options_for_select = field_options.clone();
                                                                            view! {
                                                                                <select
                                                                                    class="w-full rounded-md border border-border bg-background px-3 py-2 text-sm text-card-foreground shadow-sm outline-none transition focus:border-primary focus:ring-2 focus:ring-primary/20 disabled:cursor-not-allowed disabled:opacity-70"
                                                                                    prop:value=value_for_text
                                                                                    disabled=move || disabled.get()
                                                                                    on:change=move |event| {
                                                                                        on_settings_field_input.run((
                                                                                            field_key_for_select.clone(),
                                                                                            event_target_value(&event),
                                                                                        ))
                                                                                    }
                                                                                >
                                                                                    {options_for_select.into_iter().map(|option| {
                                                                                        let option_value = setting_option_draft_value(&field_type_for_select, &option);
                                                                                        let option_label = setting_option_label(&option);
                                                                                        view! {
                                                                                            <option value=option_value>{option_label}</option>
                                                                                        }
                                                                                    }).collect_view()}
                                                                                </select>
                                                                            }.into_any()
                                                                        } else {
                                                                            let field_key_for_input = field_key.clone();
                                                                            // Keep incomplete numeric text in the draft; browser number inputs
                                                                            // can expose invalid visible text as an empty string.
                                                                            let input_mode = if field_type == "integer" { "numeric" } else { "decimal" };
                                                                            view! {
                                                                                <input
                                                                                    type="text"
                                                                                    inputmode=input_mode
                                                                                    class="w-full rounded-md border border-border bg-background px-3 py-2 text-sm text-card-foreground shadow-sm outline-none transition focus:border-primary focus:ring-2 focus:ring-primary/20 disabled:cursor-not-allowed disabled:opacity-70"
                                                                                    prop:value=value_for_text
                                                                                    disabled=move || disabled.get()
                                                                                    on:input=move |event| {
                                                                                        on_settings_field_input.run((
                                                                                            field_key_for_input.clone(),
                                                                                            event_target_value(&event),
                                                                                        ))
                                                                                    }
                                                                                />
                                                                            }.into_any()
                                                                        }
                                                                    }
                                                                    "object" | "array" | "json" | "any" => {
                                                                        let field_key_for_input = field_key.clone();
                                                                        let placeholder = setting_field_placeholder(&field).unwrap_or_default();
                                                                        view! {
                                                                            <ComplexSettingEditor
                                                                                field_type=field_type.clone()
                                                                                placeholder=placeholder
                                                                                array_item_type=field.item_type.clone()
                                                                                schema_shape=field.shape.clone()
                                                                                value=Signal::derive(value_for_text)
                                                                                disabled=disabled
                                                                                on_input=Callback::new(move |next| {
                                                                                    on_settings_field_input.run((
                                                                                        field_key_for_input.clone(),
                                                                                        next,
                                                                                    ))
                                                                                })
                                                                            />
                                                                        }.into_any()
                                                                    }
                                                                    _ => {
                                                                        if !field_options.is_empty() {
                                                                            let field_key_for_select = field_key.clone();
                                                                            let field_type_for_select = field_type.clone();
                                                                            let options_for_select = field_options.clone();
                                                                            view! {
                                                                                <select
                                                                                    class="w-full rounded-md border border-border bg-background px-3 py-2 text-sm text-card-foreground shadow-sm outline-none transition focus:border-primary focus:ring-2 focus:ring-primary/20 disabled:cursor-not-allowed disabled:opacity-70"
                                                                                    prop:value=value_for_text
                                                                                    disabled=move || disabled.get()
                                                                                    on:change=move |event| {
                                                                                        on_settings_field_input.run((
                                                                                            field_key_for_select.clone(),
                                                                                            event_target_value(&event),
                                                                                        ))
                                                                                    }
                                                                                >
                                                                                    {options_for_select.into_iter().map(|option| {
                                                                                        let option_value = setting_option_draft_value(&field_type_for_select, &option);
                                                                                        let option_label = setting_option_label(&option);
                                                                                        view! {
                                                                                            <option value=option_value>{option_label}</option>
                                                                                        }
                                                                                    }).collect_view()}
                                                                                </select>
                                                                            }.into_any()
                                                                        } else {
                                                                            let field_key_for_input = field_key.clone();
                                                                            view! {
                                                                                <input
                                                                                    type="text"
                                                                                    class="w-full rounded-md border border-border bg-background px-3 py-2 text-sm text-card-foreground shadow-sm outline-none transition focus:border-primary focus:ring-2 focus:ring-primary/20 disabled:cursor-not-allowed disabled:opacity-70"
                                                                                    prop:value=value_for_text
                                                                                    disabled=move || disabled.get()
                                                                                    on:input=move |event| {
                                                                                        on_settings_field_input.run((
                                                                                            field_key_for_input.clone(),
                                                                                            event_target_value(&event),
                                                                                        ))
                                                                                    }
                                                                                />
                                                                            }.into_any()
                                                                        }
                                                                    }
                                                                }}
                                                            </div>
                                                        }
                                                    })
                                                    .collect_view()
                                            }}
                                        </div>
                                    </Show>
                                    <p class="mt-2 text-xs text-muted-foreground">
                                        {move || {
                                            if settings_form_supported.get() && !settings_schema_for_body.get_value().is_empty() {
                                                format!(
                                                    "{} `{}`. {}",
                                                    tr(locale, "Editing schema-driven settings for", "Редактирование schema-driven настроек для"),
                                                    selected_slug_for_body.get_value(),
                                                    tr(locale, "Complex fields accept JSON per field.", "Сложные поля принимают JSON по каждому полю.")
                                                )
                                            } else if settings_hide_raw.get() {
                                                String::new()
                                            } else {
                                                format!(
                                                    "{} `{}`.",
                                                    tr(locale, "Editing raw JSON settings for", "Редактирование raw JSON-настроек для"),
                                                    selected_slug_for_body.get_value()
                                                )
                                            }
                                        }}
                                    </p>
                                </div>

                                <VersionTrailView
                                    locale=locale
                                    version_trail=version_trail.clone()
                                    loading=loading
                                />
                            </div>
                        }
                    })
                }}
            </Show>
        </div>
    }
}
