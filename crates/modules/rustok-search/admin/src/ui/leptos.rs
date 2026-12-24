use leptos::ev::{MouseEvent, SubmitEvent};
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos::web_sys;
use leptos_router::components::A;
use leptos_ui_routing::{mounted_href, use_route_query_value, use_route_query_writer};
use rustok_auth_ui::model::ClientAuthScope;
use rustok_forms_leptos::{
    DocumentForm, DocumentFormMethod, FormCheckbox, FormField, FormInput, FormLabel, SubmitButton,
};
use rustok_grid::{ColumnFilters, GridPagination, RowSelection};
use rustok_grid_leptos::DataGrid;
use rustok_ui_core::route_selection::SEARCH_ROUTE_KEYS;
use rustok_ui_core::{AdminQueryKey, UiRouteContext};
use rustok_ui_transport::UiTransportPath;
use std::collections::BTreeMap;

use crate::i18n::t;
use crate::model::{
    LaggingSearchDocumentPayload, SearchAdminBootstrap, SearchAnalyticsPayload,
    SearchConsistencyIssuePayload, SearchDiagnosticsPayload, SearchDictionarySnapshotPayload,
    SearchFacetGroup, SearchFilterPresetPayload, SearchPreviewPayload,
};
use crate::{core, transport};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchCatalogFilterOption {
    pub value: String,
    pub label: String,
}

/// Builds a resource the response resolves.
///
/// The module admin mounts inside the layout route that declares `SsrMode::Async`, so a
/// `LocalResource` here is `pending()` on the server and the reader is served the `Suspense`
/// fallback. See `DECISIONS/2026-11-13-standalone-admin-editor-delivery.md`.
fn loaded_resource<S, Fut, T>(
    source: impl Fn() -> S + Send + Sync + 'static,
    fetcher: impl Fn(S) -> Fut + Send + Sync + 'static,
) -> Resource<T>
where
    S: PartialEq + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = T> + Send + 'static,
    T: serde::Serialize + for<'de> serde::Deserialize<'de> + Send + Sync + 'static,
{
    Resource::new(source, fetcher)
}

#[component]
pub fn SearchAdmin(
    #[prop(optional)] category_options: Vec<SearchCatalogFilterOption>,
    #[prop(optional)] attribute_options: Vec<SearchCatalogFilterOption>,
) -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let ui_locale = route_context.locale.clone();
    let route_segment = route_context
        .route_segment
        .clone()
        .unwrap_or_else(|| "search".to_string());
    let route_values: Vec<_> = SEARCH_ROUTE_KEYS
        .iter()
        .copied()
        .filter(|key| *key != AdminQueryKey::Page)
        .map(|key| (key, use_route_query_value(key.as_str())))
        .collect();
    let route_query_value = Signal::derive(move || {
        route_values
            .iter()
            .filter_map(|(key, value)| {
                value
                    .get()
                    .and_then(|value| core::optional_text(&value))
                    .map(|value| (key.as_str().to_string(), value))
            })
            .collect::<BTreeMap<_, _>>()
    });
    let query_writer = use_route_query_writer();
    let initial_route = route_query_value.get_untracked();
    let initial_query = core::preview_route_input(&initial_route, None)
        .query
        .to_string();
    let initial_locale = route_context.locale.clone();
    let on_playground = route_context.subpath_matches("playground");
    let on_diagnostics = route_context.subpath_matches("analytics");
    let on_dictionaries = route_context.subpath_matches("dictionaries");
    let badge_label = t(ui_locale.as_deref(), "search.badge", "search");
    let title_label = t(ui_locale.as_deref(), "search.title", "Search Control Plane");
    let subtitle_label = t(
        ui_locale.as_deref(),
        "search.subtitle",
        "Module-owned admin surface for search diagnostics, scoped rebuilds, and PostgreSQL FTS inspection.",
    );
    let overview_label = t(ui_locale.as_deref(), "search.tabs.overview", "Overview");
    let playground_label = t(ui_locale.as_deref(), "search.tabs.playground", "Playground");
    let analytics_label = t(ui_locale.as_deref(), "search.tabs.analytics", "Analytics");
    let dictionaries_label = t(
        ui_locale.as_deref(),
        "search.tabs.dictionaries",
        "Dictionaries",
    );
    let preview_error_label = t(
        ui_locale.as_deref(),
        "search.error.preview",
        "Failed to run search preview",
    );
    let queue_rebuild_error_label = t(
        ui_locale.as_deref(),
        "search.error.queueRebuild",
        "Failed to queue search rebuild",
    );
    let rebuild_queued_template = t(
        ui_locale.as_deref(),
        "search.feedback.rebuildQueued",
        "Rebuild queued for {scope} scope{suffix}.",
    );
    let invalid_settings_json_label = t(
        ui_locale.as_deref(),
        "search.error.invalidSettingsJson",
        "Settings config must be valid JSON.",
    );
    let settings_saved_label = t(
        ui_locale.as_deref(),
        "search.feedback.settingsSaved",
        "Search settings saved.",
    );
    let save_settings_error_label = t(
        ui_locale.as_deref(),
        "search.error.saveSettings",
        "Failed to save search settings",
    );
    let load_bootstrap_error = t(
        ui_locale.as_deref(),
        "search.error.loadBootstrap",
        "Failed to load search bootstrap data",
    );

    let token = rustok_auth_ui::ui::leptos::hooks::use_token();
    let tenant = rustok_auth_ui::ui::leptos::hooks::use_tenant();

    let transport_path =
        use_context::<UiTransportPath>().unwrap_or_else(transport::selected_transport_path);
    let scriptless = cfg!(feature = "ssr") && transport_path == UiTransportPath::Graphql;
    let header = view! {
            <header class="flex flex-col gap-4 rounded-2xl border border-border bg-card p-6 shadow-sm lg:flex-row lg:items-start lg:justify-between">
                <div class="space-y-2">
                    <span class="inline-flex items-center rounded-full border border-border px-3 py-1 text-xs font-medium text-muted-foreground">{badge_label}</span>
                    <h1 class="text-2xl font-semibold text-card-foreground">{title_label}</h1>
                    <p class="max-w-3xl text-sm text-muted-foreground">
                        {subtitle_label}
                    </p>
                </div>
                <div class="flex flex-wrap gap-2">
                    <A href=core::module_overview_href(route_segment.as_str()) attr:class=core::tab_class(!on_playground && !on_diagnostics && !on_dictionaries)>{overview_label.clone()}</A>
                    <A href=core::module_section_href(route_segment.as_str(), "playground") attr:class=core::tab_class(on_playground)>{playground_label.clone()}</A>
                    <A href=core::module_section_href(route_segment.as_str(), "analytics") attr:class=core::tab_class(on_diagnostics)>{analytics_label.clone()}</A>
                    <A href=core::module_section_href(route_segment.as_str(), "dictionaries") attr:class=core::tab_class(on_dictionaries)>{dictionaries_label.clone()}</A>
                </div>
            </header>
    };

    if scriptless && on_playground {
        return view! {
            <div class="space-y-6">
                {header}
                {document_playground(
                    initial_route, ui_locale,
                    mounted_href(&core::module_section_href(&route_segment, "playground")),
                    category_options, attribute_options,
                )}
            </div>
        }
        .into_any();
    }

    let auth = rustok_auth_ui::ui::leptos::hooks::use_auth();
    let (query, set_query) = signal(initial_query);
    let (channel_id, set_channel_id) = signal(String::new());
    let (entity_types, set_entity_types) = signal(String::new());
    let (source_modules, set_source_modules) = signal(String::new());
    let (statuses, set_statuses) = signal(String::new());
    let (category_ids, set_category_ids) = signal(String::new());
    let (attribute_code, set_attribute_code) = signal(String::new());
    let (attribute_values, set_attribute_values) = signal(String::new());
    let (attribute_min, set_attribute_min) = signal(String::new());
    let (attribute_max, set_attribute_max) = signal(String::new());
    let (sort_attribute_code, set_sort_attribute_code) = signal(String::new());
    let (sort_desc, set_sort_desc) = signal(false);
    let (ranking_profile, set_ranking_profile) = signal(String::new());
    let (preset_key, set_preset_key) = signal(String::new());
    let (raw_preview, set_preview) = signal(Option::<SearchPreviewPayload>::None);
    let (raw_preview_error, set_preview_error) = signal(Option::<String>::None);
    let preview_scope = RwSignal::new(None::<ClientAuthScope>);
    let preview_request_generation = RwSignal::new(0_u64);
    let last_route = RwSignal::new(None::<(ClientAuthScope, BTreeMap<String, String>)>);
    let read_auth = auth.clone();
    let current_scope = Signal::derive(move || {
        let scope = read_auth.client_scope();
        scope.is_ready() && preview_scope.get() == Some(scope)
    });
    let preview = Signal::derive(move || current_scope.get().then(|| raw_preview.get()).flatten());
    let preview_error = Signal::derive(move || {
        current_scope
            .get()
            .then(|| raw_preview_error.get())
            .flatten()
    });
    let (refresh_nonce, set_refresh_nonce) = signal(0_u64);
    let (rebuild_busy, set_rebuild_busy) = signal(false);
    let (rebuild_feedback, set_rebuild_feedback) = signal(Option::<String>::None);
    let (rebuild_target_type, set_rebuild_target_type) = signal("search".to_string());
    let (rebuild_target_id, set_rebuild_target_id) = signal(String::new());
    let (raw_busy, set_busy) = signal(false);
    let busy = Signal::derive(move || current_scope.get() && raw_busy.get());
    let (settings_active_engine, set_settings_active_engine) = signal("postgres".to_string());
    let (settings_fallback_engine, set_settings_fallback_engine) = signal("postgres".to_string());
    let (settings_config, set_settings_config) = signal("{}".to_string());
    let (ranking_default_profile, set_ranking_default_profile) = signal("balanced".to_string());
    let (ranking_preview_profile, set_ranking_preview_profile) = signal("balanced".to_string());
    let (ranking_storefront_profile, set_ranking_storefront_profile) =
        signal("balanced".to_string());
    let (ranking_admin_global_profile, set_ranking_admin_global_profile) =
        signal("exact".to_string());
    let (preview_presets_config, set_preview_presets_config) = signal("[]".to_string());
    let (storefront_presets_config, set_storefront_presets_config) = signal("[]".to_string());
    let (settings_busy, set_settings_busy) = signal(false);
    let (settings_feedback, set_settings_feedback) = signal(Option::<String>::None);
    let preview_query_writer = query_writer.clone();

    let bootstrap = loaded_resource(
        move || (token.get(), tenant.get(), refresh_nonce.get()),
        move |(token_value, tenant_value, _)| async move {
            transport::fetch_bootstrap(token_value, tenant_value).await
        },
    );
    let lagging_documents = loaded_resource(
        move || (token.get(), tenant.get(), refresh_nonce.get()),
        move |(token_value, tenant_value, _)| async move {
            transport::fetch_lagging_documents(token_value, tenant_value, Some(25)).await
        },
    );
    let consistency_issues = loaded_resource(
        move || (token.get(), tenant.get(), refresh_nonce.get()),
        move |(token_value, tenant_value, _)| async move {
            transport::fetch_consistency_issues(token_value, tenant_value, Some(25)).await
        },
    );
    let search_analytics = loaded_resource(
        move || (token.get(), tenant.get(), refresh_nonce.get()),
        move |(token_value, tenant_value, _)| async move {
            transport::fetch_search_analytics(token_value, tenant_value, Some(7), Some(10)).await
        },
    );
    let filter_presets = loaded_resource(
        move || (token.get(), tenant.get(), refresh_nonce.get()),
        move |(token_value, tenant_value, _)| async move {
            transport::fetch_filter_presets(
                transport_path,
                token_value,
                tenant_value,
                "search_preview",
            )
            .await
        },
    );

    let settings_bootstrap = bootstrap;
    Effect::new(move |_| {
        if let Some(Ok(bootstrap)) = settings_bootstrap.get() {
            set_settings_active_engine.set(bootstrap.search_settings_preview.active_engine.clone());
            set_settings_fallback_engine
                .set(bootstrap.search_settings_preview.fallback_engine.clone());
            set_settings_config.set(core::pretty_json_string(
                &bootstrap.search_settings_preview.config,
            ));
            if let Some(config) =
                core::parse_json_for_editor(&bootstrap.search_settings_preview.config)
            {
                set_ranking_default_profile
                    .set(core::extract_ranking_profile_value(&config, "default"));
                set_ranking_preview_profile.set(core::extract_ranking_profile_value(
                    &config,
                    "search_preview",
                ));
                set_ranking_storefront_profile.set(core::extract_ranking_profile_value(
                    &config,
                    "storefront_search",
                ));
                set_ranking_admin_global_profile.set(core::extract_ranking_profile_value(
                    &config,
                    "admin_global_search",
                ));
                set_preview_presets_config.set(core::extract_surface_presets_json(
                    &config,
                    "search_preview",
                ));
                set_storefront_presets_config.set(core::extract_surface_presets_json(
                    &config,
                    "storefront_search",
                ));
            }
        }
    });

    let submit_auth = auth.clone();
    let invalid_filters = t(
        ui_locale.as_deref(),
        "search.playground.invalidFilters",
        "Check the filter values and provide an attribute code for attribute values or bounds.",
    );
    let run_preview = Callback::new(move |write_url: bool| {
        let scope = submit_auth.client_scope_untracked();
        if !scope.is_ready() {
            return;
        }
        let request = preview_request_generation.get_untracked().wrapping_add(1);
        preview_request_generation.set(request);
        preview_scope.set(Some(scope));
        set_preview.set(None);
        set_preview_error.set(None);
        set_busy.set(true);
        let query_value = query.get_untracked();
        let channel_id_value = channel_id.get_untracked();
        let entity_types_value = entity_types.get_untracked();
        let source_modules_value = source_modules.get_untracked();
        let statuses_value = statuses.get_untracked();
        let category_ids_value = category_ids.get_untracked();
        let attribute_code_value = attribute_code.get_untracked();
        let attribute_values_value = attribute_values.get_untracked();
        let attribute_min_value = attribute_min.get_untracked();
        let attribute_max_value = attribute_max.get_untracked();
        let sort_attribute_code_value = sort_attribute_code.get_untracked();
        let ranking_profile_value = ranking_profile.get_untracked();
        let preset_key_value = preset_key.get_untracked();
        let form = core::SearchPreviewFormInput {
            query: &query_value,
            channel_id: &channel_id_value,
            entity_types: &entity_types_value,
            source_modules: &source_modules_value,
            statuses: &statuses_value,
            category_ids: &category_ids_value,
            attribute_code: &attribute_code_value,
            attribute_values: &attribute_values_value,
            attribute_min: &attribute_min_value,
            attribute_max: &attribute_max_value,
            sort_attribute_code: &sort_attribute_code_value,
            sort_desc: sort_desc.get_untracked(),
            ranking_profile: &ranking_profile_value,
            preset_key: &preset_key_value,
            locale: initial_locale.clone(),
        };
        let route = if write_url {
            core::preview_route_snapshot(&form)
        } else {
            route_query_value.get_untracked()
        };
        if !core::preview_route_valid(&route) {
            set_preview_error.set(Some(invalid_filters.clone()));
            set_busy.set(false);
            return;
        }
        let core::SearchPreviewRequest {
            query,
            locale,
            ranking_profile,
            preset_key,
            filters,
            ..
        } = core::build_search_preview_request(form);
        let token_value = token.get_untracked();
        let tenant_value = tenant.get_untracked();
        if write_url {
            last_route.set(Some((scope, route.clone())));
            preview_query_writer.update(
                SEARCH_ROUTE_KEYS
                    .iter()
                    .filter(|key| **key != AdminQueryKey::Page)
                    .map(|key| (key.as_str().to_string(), route.get(key.as_str()).cloned()))
                    .collect(),
                true,
            );
        }
        spawn_local({
            let preview_error_label = preview_error_label.clone();
            let response_auth = submit_auth.clone();
            let request_signal = preview_request_generation;
            async move {
                if request_signal.try_get_untracked() != Some(request)
                    || response_auth.client_scope_untracked() != scope
                {
                    return;
                }
                let response = transport::fetch_search_preview(
                    transport_path,
                    token_value,
                    tenant_value,
                    query,
                    locale,
                    ranking_profile,
                    preset_key,
                    filters,
                )
                .await;
                if request_signal.try_get_untracked() != Some(request) {
                    return;
                }
                if !core::preview_response_is_current(
                    request_signal.try_get_untracked(),
                    request,
                    response_auth.client_scope_untracked(),
                    scope,
                ) {
                    return;
                }
                match response {
                    Ok(result) => drop(set_preview.try_set(Some(result))),
                    Err(_) => {
                        tracing::warn!("Search preview request failed");
                        drop(set_preview_error.try_set(Some(preview_error_label)));
                    }
                }
                if set_busy.try_set(false).is_some() {
                    tracing::debug!("Search preview busy signal was disposed");
                }
            }
        });
    });

    // URL changes restore the full submitted form. A URL written by this submit
    // must not launch another request.
    Effect::new(move |_| {
        if !on_playground {
            return;
        }
        let scope = auth.client_scope();
        let route_query = route_query_value.get();
        if last_route.get_untracked() == Some((scope, route_query.clone())) {
            return;
        }
        last_route.set(Some((scope, route_query.clone())));
        preview_request_generation.update(|generation| *generation = generation.wrapping_add(1));
        preview_scope.set(None);
        set_preview.set(None);
        set_preview_error.set(None);
        set_busy.set(false);
        let input = core::preview_route_input(&route_query, None);
        set_query.set(input.query.to_string());
        set_channel_id.set(input.channel_id.to_string());
        set_entity_types.set(input.entity_types.to_string());
        set_source_modules.set(input.source_modules.to_string());
        set_statuses.set(input.statuses.to_string());
        set_category_ids.set(input.category_ids.to_string());
        set_attribute_code.set(input.attribute_code.to_string());
        set_attribute_values.set(input.attribute_values.to_string());
        set_attribute_min.set(input.attribute_min.to_string());
        set_attribute_max.set(input.attribute_max.to_string());
        set_sort_attribute_code.set(input.sort_attribute_code.to_string());
        set_ranking_profile.set(input.ranking_profile.to_string());
        set_preset_key.set(input.preset_key.to_string());
        set_sort_desc.set(input.sort_desc);
        if scope.is_ready() && !route_query.is_empty() {
            run_preview.run(false);
        }
    });

    let queue_rebuild = Callback::new(move |_| {
        set_rebuild_busy.set(true);
        set_rebuild_feedback.set(None);
        spawn_local({
            let token_value = token.get_untracked();
            let tenant_value = tenant.get_untracked();
            let target_type = rebuild_target_type.get_untracked();
            let target_id = core::optional_text(&rebuild_target_id.get_untracked());
            let rebuild_queued_template = rebuild_queued_template.clone();
            let queue_rebuild_error_label = queue_rebuild_error_label.clone();
            async move {
                match transport::trigger_search_rebuild(
                    token_value,
                    tenant_value,
                    Some(target_type.clone()),
                    target_id,
                )
                .await
                {
                    Ok(result) => {
                        set_rebuild_feedback.set(Some(core::render_rebuild_feedback(
                            rebuild_queued_template.as_str(),
                            result.target_type.as_str(),
                            result.target_id.as_deref(),
                        )));
                        set_refresh_nonce.update(|value| *value += 1);
                    }
                    Err(err) => set_rebuild_feedback.set(Some(core::error_with_context(
                        queue_rebuild_error_label.as_str(),
                        &err.to_string(),
                    ))),
                }
                set_rebuild_busy.set(false);
            }
        });
    });

    view! {
        <div class="space-y-6">
            {header}

            <Suspense fallback=move || view! { <div class="h-32 animate-pulse rounded-2xl bg-muted"></div> }>
                {let view_bootstrap = bootstrap;
                move || {
                    view_bootstrap.get().map(|result| match result {
                        Ok(bootstrap) => {
                            if on_playground {
                                playground_view(
                                    ui_locale.clone(),
                                    query,
                                    set_query,
                                    channel_id,
                                    set_channel_id,
                                    entity_types,
                                    set_entity_types,
                                    source_modules,
                                    set_source_modules,
                                    statuses,
                                    set_statuses,
                                    category_ids,
                                    set_category_ids,
                                    category_options.clone(),
                                    attribute_code,
                                    set_attribute_code,
                                    attribute_options.clone(),
                                    attribute_values,
                                    set_attribute_values,
                                    attribute_min,
                                    set_attribute_min,
                                    attribute_max,
                                    set_attribute_max,
                                    sort_attribute_code,
                                    set_sort_attribute_code,
                                    sort_desc,
                                    set_sort_desc,
                                    ranking_profile,
                                    set_ranking_profile,
                                    preset_key,
                                    set_preset_key,
                                    filter_presets,
                                    preview,
                                    preview_error,
                                    busy,
                                    run_preview,
                                ).into_any()
                            } else if on_diagnostics {
                                analytics_view(
                                    ui_locale.clone(),
                                    bootstrap.search_diagnostics,
                                    lagging_documents,
                                    consistency_issues,
                                    search_analytics,
                                )
                                .into_any()
                            } else if on_dictionaries {
                                view! { <DictionariesView /> }.into_any()
                            } else {
                                let invalid_settings_json_label =
                                    invalid_settings_json_label.clone();
                                let settings_saved_label = settings_saved_label.clone();
                                let save_settings_error_label =
                                    save_settings_error_label.clone();
                                let settings_locale = ui_locale.clone();
                                let save_settings = Callback::new(move |_| {
                                    let invalid_settings_json_label =
                                        invalid_settings_json_label.clone();
                                    let settings_saved_label = settings_saved_label.clone();
                                    let save_settings_error_label =
                                        save_settings_error_label.clone();
                                    let config = settings_config.get_untracked();
                                    let preview_presets_label = t(
                                        settings_locale.as_deref(),
                                        "search.relevance.previewPresets",
                                        "Preview filter presets",
                                    );
                                    let storefront_presets_label = t(
                                        settings_locale.as_deref(),
                                        "search.relevance.storefrontPresets",
                                        "Storefront filter presets",
                                    );
                                    let editor_array_json = t(
                                        settings_locale.as_deref(),
                                        "search.error.editorArrayJson",
                                        "{label} must be valid JSON: {err}",
                                    );
                                    let editor_array_type = t(
                                        settings_locale.as_deref(),
                                        "search.error.editorArrayType",
                                        "{label} must be a JSON array.",
                                    );
                                    let merged_config = match core::merge_relevance_editor_config(
                                        core::RelevanceEditorConfigInput {
                                            config_text: &config,
                                            ranking_default: &ranking_default_profile.get_untracked(),
                                            ranking_preview: &ranking_preview_profile.get_untracked(),
                                            ranking_storefront: &ranking_storefront_profile.get_untracked(),
                                            ranking_admin_global: &ranking_admin_global_profile.get_untracked(),
                                            preview_presets: &preview_presets_config.get_untracked(),
                                            storefront_presets: &storefront_presets_config.get_untracked(),
                                        },
                                        core::RelevanceEditorMessages {
                                            invalid_settings_json: invalid_settings_json_label.as_str(),
                                            settings_root_object: t(
                                                settings_locale.as_deref(),
                                                "search.error.settingsConfigRootObject",
                                                "Settings config root must be a JSON object.",
                                            )
                                            .as_str(),
                                            preview_presets_label: preview_presets_label.as_str(),
                                            storefront_presets_label: storefront_presets_label.as_str(),
                                            editor_array_json: editor_array_json.as_str(),
                                            editor_array_type: editor_array_type.as_str(),
                                            serialize_merged_settings: t(
                                                settings_locale.as_deref(),
                                                "search.error.serializeMergedSettings",
                                                "Failed to serialize merged search settings config",
                                            )
                                            .as_str(),
                                        },
                                    ) {
                                        Ok(config) => config,
                                        Err(err) => {
                                            set_settings_feedback.set(Some(err));
                                            return;
                                        }
                                    };
                                    if core::parse_json_for_editor(&merged_config).is_none() {
                                        set_settings_feedback
                                            .set(Some(invalid_settings_json_label.clone()));
                                        return;
                                    }

                                    set_settings_busy.set(true);
                                    set_settings_feedback.set(None);
                                    spawn_local({
                                        let token_value = token.get_untracked();
                                        let tenant_value = tenant.get_untracked();
                                        let active_engine =
                                            settings_active_engine.get_untracked();
                                        let fallback_engine =
                                            settings_fallback_engine.get_untracked();
                                        let settings_saved_label =
                                            settings_saved_label.clone();
                                        let save_settings_error_label =
                                            save_settings_error_label.clone();
                                        async move {
                                            match transport::update_search_settings(
                                                token_value,
                                                tenant_value,
                                                active_engine,
                                                Some(fallback_engine),
                                                merged_config,
                                            )
                                            .await
                                            {
                                                Ok(settings) => {
                                                    set_settings_feedback
                                                        .set(Some(settings_saved_label));
                                                    set_settings_active_engine
                                                        .set(settings.active_engine.clone());
                                                    set_settings_fallback_engine
                                                        .set(settings.fallback_engine.clone());
                                                    set_settings_config.set(core::pretty_json_string(
                                                        &settings.config,
                                                    ));
                                                    if let Some(config) =
                                                        core::parse_json_for_editor(&settings.config)
                                                    {
                                                        set_ranking_default_profile.set(
                                                            core::extract_ranking_profile_value(
                                                                &config, "default",
                                                            ),
                                                        );
                                                        set_ranking_preview_profile.set(
                                                            core::extract_ranking_profile_value(
                                                                &config,
                                                                "search_preview",
                                                            ),
                                                        );
                                                        set_ranking_storefront_profile.set(
                                                            core::extract_ranking_profile_value(
                                                                &config,
                                                                "storefront_search",
                                                            ),
                                                        );
                                                        set_ranking_admin_global_profile.set(
                                                            core::extract_ranking_profile_value(
                                                                &config,
                                                                "admin_global_search",
                                                            ),
                                                        );
                                                        set_preview_presets_config.set(
                                                            core::extract_surface_presets_json(
                                                                &config,
                                                                "search_preview",
                                                            ),
                                                        );
                                                        set_storefront_presets_config.set(
                                                            core::extract_surface_presets_json(
                                                                &config,
                                                                "storefront_search",
                                                            ),
                                                        );
                                                    }
                                                    set_refresh_nonce
                                                        .update(|value| *value += 1);
                                                }
                                                Err(err) => set_settings_feedback.set(Some(
                                                    core::error_with_context(save_settings_error_label.as_str(), &err.to_string()),
                                                )),
                                            }
                                            set_settings_busy.set(false);
                                        }
                                    });
                                });
                                overview_view(
                                    ui_locale.clone(),
                                    bootstrap,
                                    settings_active_engine,
                                    set_settings_active_engine,
                                    settings_fallback_engine,
                                    set_settings_fallback_engine,
                                    settings_config,
                                    set_settings_config,
                                    ranking_default_profile,
                                    set_ranking_default_profile,
                                    ranking_preview_profile,
                                    set_ranking_preview_profile,
                                    ranking_storefront_profile,
                                    set_ranking_storefront_profile,
                                    ranking_admin_global_profile,
                                    set_ranking_admin_global_profile,
                                    preview_presets_config,
                                    set_preview_presets_config,
                                    storefront_presets_config,
                                    set_storefront_presets_config,
                                    settings_busy,
                                    settings_feedback,
                                    save_settings,
                                    rebuild_target_type,
                                    set_rebuild_target_type,
                                    rebuild_target_id,
                                    set_rebuild_target_id,
                                    rebuild_busy,
                                    rebuild_feedback,
                                    queue_rebuild,
                                ).into_any()
                            }
                        }
                        Err(err) => view! {
                            <div class="rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">
                                {core::error_with_context(load_bootstrap_error.as_str(), &err.to_string())}
                            </div>
                        }.into_any(),
                    })
                }}
            </Suspense>
        </div>
    }.into_any()
}

#[allow(clippy::too_many_arguments)]
fn overview_view(
    ui_locale: Option<String>,
    bootstrap: SearchAdminBootstrap,
    settings_active_engine: ReadSignal<String>,
    set_settings_active_engine: WriteSignal<String>,
    settings_fallback_engine: ReadSignal<String>,
    set_settings_fallback_engine: WriteSignal<String>,
    settings_config: ReadSignal<String>,
    set_settings_config: WriteSignal<String>,
    ranking_default_profile: ReadSignal<String>,
    set_ranking_default_profile: WriteSignal<String>,
    ranking_preview_profile: ReadSignal<String>,
    set_ranking_preview_profile: WriteSignal<String>,
    ranking_storefront_profile: ReadSignal<String>,
    set_ranking_storefront_profile: WriteSignal<String>,
    ranking_admin_global_profile: ReadSignal<String>,
    set_ranking_admin_global_profile: WriteSignal<String>,
    preview_presets_config: ReadSignal<String>,
    set_preview_presets_config: WriteSignal<String>,
    storefront_presets_config: ReadSignal<String>,
    set_storefront_presets_config: WriteSignal<String>,
    settings_busy: ReadSignal<bool>,
    settings_feedback: ReadSignal<Option<String>>,
    save_settings: Callback<MouseEvent>,
    rebuild_target_type: ReadSignal<String>,
    set_rebuild_target_type: WriteSignal<String>,
    rebuild_target_id: ReadSignal<String>,
    set_rebuild_target_id: WriteSignal<String>,
    rebuild_busy: ReadSignal<bool>,
    rebuild_feedback: ReadSignal<Option<String>>,
    queue_rebuild: Callback<MouseEvent>,
) -> impl IntoView {
    let locale = ui_locale.as_deref();
    let profile_balanced = t(locale, "search.profile.balanced", "balanced");
    let profile_exact = t(locale, "search.profile.exact", "exact");
    let profile_fresh = t(locale, "search.profile.fresh", "fresh");
    let profile_catalog = t(locale, "search.profile.catalog", "catalog");
    let profile_content = t(locale, "search.profile.content", "content");
    let saving_label = t(locale, "search.action.saving", "Saving...");
    let save_settings_label = t(locale, "search.action.saveSettings", "Save Search Settings");
    let queueing_label = t(locale, "search.action.queueing", "Queueing...");
    let queue_rebuild_label = t(locale, "search.action.queueRebuild", "Queue Rebuild");
    view! {
        <section class="space-y-6">
            <div class="grid gap-4 md:grid-cols-2 xl:grid-cols-4">
                <InfoCard title=t(locale, "search.overview.activeEngine.title", "Active engine") value=bootstrap.search_settings_preview.active_engine detail=t(locale, "search.overview.activeEngine.detail", "Effective search settings for the current tenant.") />
                <InfoCard title=t(locale, "search.overview.fallbackEngine.title", "Fallback engine") value=bootstrap.search_settings_preview.fallback_engine detail=t(locale, "search.overview.fallbackEngine.detail", "Used when an external engine is configured but unavailable.") />
                <InfoCard title=t(locale, "search.overview.availableEngines.title", "Available engines") value=bootstrap.available_search_engines.len().to_string() detail=t(locale, "search.overview.availableEngines.detail", "Only connectors installed in the runtime appear here.") />
                <InfoCard title=t(locale, "search.overview.updatedAt.title", "Updated at") value=bootstrap.search_settings_preview.updated_at detail=t(locale, "search.overview.updatedAt.detail", "Timestamp of the effective settings record.") />
            </div>
            <div class="grid gap-4 md:grid-cols-2 xl:grid-cols-6 2xl:grid-cols-7">
                <DiagnosticsCard diagnostics=bootstrap.search_diagnostics.clone() ui_locale=ui_locale.clone() />
                <InfoCard title=t(locale, "search.overview.documents.title", "Documents") value=bootstrap.search_diagnostics.total_documents.to_string() detail=t(locale, "search.overview.documents.detail", "Total search documents in rustok-search storage.") />
                <InfoCard title=t(locale, "search.overview.publicDocs.title", "Public docs") value=bootstrap.search_diagnostics.public_documents.to_string() detail=t(locale, "search.overview.publicDocs.detail", "Published documents visible to storefront search.") />
                <InfoCard title=t(locale, "search.overview.staleDocs.title", "Stale docs") value=bootstrap.search_diagnostics.stale_documents.to_string() detail=t(locale, "search.overview.staleDocs.detail", "Documents where indexed_at lags behind source updated_at.") />
                <InfoCard title=t(locale, "search.overview.missingDocs.title", "Missing docs") value=bootstrap.search_diagnostics.missing_documents.to_string() detail=t(locale, "search.overview.missingDocs.detail", "Source rows that should exist in search_documents but do not.") />
                <InfoCard title=t(locale, "search.overview.orphanedDocs.title", "Orphaned docs") value=bootstrap.search_diagnostics.orphaned_documents.to_string() detail=t(locale, "search.overview.orphanedDocs.detail", "Search documents that no longer have a matching source row.") />
                <InfoCard title=t(locale, "search.overview.maxLag.title", "Max lag") value=core::format_seconds(bootstrap.search_diagnostics.max_lag_seconds) detail=t(locale, "search.overview.maxLag.detail", "Worst-case lag between source update and search projection.") />
            </div>
            <section class="rounded-2xl border border-border bg-card p-6 shadow-sm">
                <div class="space-y-1">
                    <h2 class="text-lg font-semibold text-card-foreground">{t(locale, "search.settings.title", "Engine Settings")}</h2>
                    <p class="text-sm text-muted-foreground">
                        {t(locale, "search.settings.subtitle", "Save the effective search engine selection and JSON config for the current tenant. Only engines installed in the runtime appear here.")}
                    </p>
                </div>
                <div class="mt-5 grid gap-4 md:grid-cols-2">
                    <label class="block space-y-2">
                        <span class="text-sm font-medium text-card-foreground">{t(locale, "search.settings.activeEngine", "Active engine")}</span>
                        <select class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=settings_active_engine on:change=move |ev| set_settings_active_engine.set(event_target_value(&ev))>
                            {bootstrap.available_search_engines.iter().map(|engine| view! {
                                <option value=engine.kind.clone()>{core::engine_option_label(&engine.label, &engine.kind)}</option>
                            }).collect_view()}
                        </select>
                    </label>
                    <label class="block space-y-2">
                        <span class="text-sm font-medium text-card-foreground">{t(locale, "search.settings.fallbackEngine", "Fallback engine")}</span>
                        <select class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=settings_fallback_engine on:change=move |ev| set_settings_fallback_engine.set(event_target_value(&ev))>
                            {bootstrap.available_search_engines.iter().map(|engine| view! {
                                <option value=engine.kind.clone()>{core::engine_option_label(&engine.label, &engine.kind)}</option>
                            }).collect_view()}
                        </select>
                    </label>
                </div>
                <div class="mt-6 rounded-xl border border-border bg-muted/20 p-4">
                    <div class="space-y-1">
                        <h3 class="text-base font-semibold text-card-foreground">{t(locale, "search.relevance.title", "Relevance Settings")}</h3>
                        <p class="text-sm text-muted-foreground">
                            {t(locale, "search.relevance.subtitle", "Structured editor for ranking defaults and filter presets. These values are merged back into `search_settings.config` on save.")}
                        </p>
                    </div>
                    <div class="mt-4 grid gap-4 xl:grid-cols-2">
                        <label class="block space-y-2">
                            <span class="text-sm font-medium text-card-foreground">{t(locale, "search.relevance.defaultProfile", "Default ranking profile")}</span>
                            <select class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=ranking_default_profile on:change=move |ev| set_ranking_default_profile.set(event_target_value(&ev))>
                                <option value="balanced">{profile_balanced.clone()}</option>
                                <option value="exact">{profile_exact.clone()}</option>
                                <option value="fresh">{profile_fresh.clone()}</option>
                                <option value="catalog">{profile_catalog.clone()}</option>
                                <option value="content">{profile_content.clone()}</option>
                            </select>
                        </label>
                        <label class="block space-y-2">
                            <span class="text-sm font-medium text-card-foreground">{t(locale, "search.relevance.previewProfile", "Preview ranking profile")}</span>
                            <select class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=ranking_preview_profile on:change=move |ev| set_ranking_preview_profile.set(event_target_value(&ev))>
                                <option value="balanced">{profile_balanced.clone()}</option>
                                <option value="exact">{profile_exact.clone()}</option>
                                <option value="fresh">{profile_fresh.clone()}</option>
                                <option value="catalog">{profile_catalog.clone()}</option>
                                <option value="content">{profile_content.clone()}</option>
                            </select>
                        </label>
                        <label class="block space-y-2">
                            <span class="text-sm font-medium text-card-foreground">{t(locale, "search.relevance.storefrontProfile", "Storefront ranking profile")}</span>
                            <select class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=ranking_storefront_profile on:change=move |ev| set_ranking_storefront_profile.set(event_target_value(&ev))>
                                <option value="balanced">{profile_balanced.clone()}</option>
                                <option value="exact">{profile_exact.clone()}</option>
                                <option value="fresh">{profile_fresh.clone()}</option>
                                <option value="catalog">{profile_catalog.clone()}</option>
                                <option value="content">{profile_content.clone()}</option>
                            </select>
                        </label>
                        <label class="block space-y-2">
                            <span class="text-sm font-medium text-card-foreground">{t(locale, "search.relevance.adminGlobalProfile", "Admin global ranking profile")}</span>
                            <select class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=ranking_admin_global_profile on:change=move |ev| set_ranking_admin_global_profile.set(event_target_value(&ev))>
                                <option value="balanced">{profile_balanced.clone()}</option>
                                <option value="exact">{profile_exact.clone()}</option>
                                <option value="fresh">{profile_fresh.clone()}</option>
                                <option value="catalog">{profile_catalog.clone()}</option>
                                <option value="content">{profile_content.clone()}</option>
                            </select>
                        </label>
                    </div>
                    <div class="mt-4 grid gap-4 xl:grid-cols-2">
                        <label class="block space-y-2">
                            <span class="text-sm font-medium text-card-foreground">{t(locale, "search.relevance.previewPresets", "Preview filter presets (JSON array)")}</span>
                            <textarea class="min-h-[12rem] w-full rounded-lg border border-input bg-background px-3 py-2 font-mono text-sm" prop:value=preview_presets_config on:input=move |ev| set_preview_presets_config.set(event_target_value(&ev)) />
                            <p class="text-xs text-muted-foreground">{t(locale, "search.relevance.previewPresetsHint", "Each item supports: key, label, entity_types, source_modules, statuses, ranking_profile.")}</p>
                        </label>
                        <label class="block space-y-2">
                            <span class="text-sm font-medium text-card-foreground">{t(locale, "search.relevance.storefrontPresets", "Storefront filter presets (JSON array)")}</span>
                            <textarea class="min-h-[12rem] w-full rounded-lg border border-input bg-background px-3 py-2 font-mono text-sm" prop:value=storefront_presets_config on:input=move |ev| set_storefront_presets_config.set(event_target_value(&ev)) />
                            <p class="text-xs text-muted-foreground">{t(locale, "search.relevance.storefrontPresetsHint", "Presets drive public tabs and default filter scopes for `storefrontSearch`.")}</p>
                        </label>
                    </div>
                </div>
                <label class="mt-4 block space-y-2">
                    <span class="text-sm font-medium text-card-foreground">{t(locale, "search.settings.engineConfig", "Engine config (JSON)")}</span>
                    <textarea class="min-h-[14rem] w-full rounded-lg border border-input bg-background px-3 py-2 font-mono text-sm" prop:value=settings_config on:input=move |ev| set_settings_config.set(event_target_value(&ev)) />
                </label>
                <Show when=move || settings_feedback.get().is_some()>
                    <div class="mt-4 rounded-xl border border-border bg-muted/20 px-4 py-3 text-sm text-muted-foreground">
                        {move || settings_feedback.get().unwrap_or_default()}
                    </div>
                </Show>
                <div class="mt-4 flex justify-end">
                    <button type="button" class="inline-flex items-center justify-center rounded-lg bg-primary px-4 py-2 text-sm font-medium text-primary-foreground transition hover:bg-primary/90 disabled:opacity-50" disabled=move || settings_busy.get() on:click=move |ev| save_settings.run(ev)>
                        {move || if settings_busy.get() { saving_label.clone() } else { save_settings_label.clone() }}
                    </button>
                </div>
            </section>
            <section class="rounded-2xl border border-border bg-card p-6 shadow-sm">
                <div class="space-y-1">
                    <h2 class="text-lg font-semibold text-card-foreground">{t(locale, "search.rebuild.title", "Scoped Rebuild")}</h2>
                    <p class="text-sm text-muted-foreground">
                        {t(locale, "search.rebuild.subtitle", "Queue tenant-wide or scoped rebuilds. `content` and `product` rebuild the whole slice when target ID is empty, or a single entity when target ID is provided.")}
                    </p>
                </div>
                <div class="mt-5 grid gap-4 md:grid-cols-[14rem_minmax(0,1fr)_auto]">
                    <label class="block space-y-2">
                        <span class="text-sm font-medium text-card-foreground">{t(locale, "search.rebuild.scope", "Scope")}</span>
                        <select class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=rebuild_target_type on:change=move |ev| set_rebuild_target_type.set(event_target_value(&ev))>
                            <option value="search">{t(locale, "search.scope.search", "search")}</option>
                            <option value="content">{t(locale, "search.scope.content", "content")}</option>
                            <option value="product">{t(locale, "search.scope.product", "product")}</option>
                        </select>
                    </label>
                    <label class="block space-y-2">
                        <span class="text-sm font-medium text-card-foreground">{t(locale, "search.rebuild.targetId", "Target ID (optional)")}</span>
                        <input type="text" class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" placeholder=t(locale, "search.rebuild.targetIdPlaceholder", "UUID for single node/product rebuild") prop:value=rebuild_target_id on:input=move |ev| set_rebuild_target_id.set(event_target_value(&ev)) />
                    </label>
                    <div class="flex items-end">
                        <button type="button" class="inline-flex items-center justify-center rounded-lg bg-primary px-4 py-2 text-sm font-medium text-primary-foreground transition hover:bg-primary/90 disabled:opacity-50" disabled=move || rebuild_busy.get() on:click=move |ev| queue_rebuild.run(ev)>
                            {move || if rebuild_busy.get() { queueing_label.clone() } else { queue_rebuild_label.clone() }}
                        </button>
                    </div>
                </div>
                <Show when=move || rebuild_feedback.get().is_some()>
                    <div class="mt-4 rounded-xl border border-border bg-muted/20 px-4 py-3 text-sm text-muted-foreground">
                        {move || rebuild_feedback.get().unwrap_or_default()}
                    </div>
                </Show>
            </section>
        </section>
    }
}

#[allow(clippy::too_many_arguments)]
fn playground_view(
    ui_locale: Option<String>,
    query: ReadSignal<String>,
    set_query: WriteSignal<String>,
    channel_id: ReadSignal<String>,
    set_channel_id: WriteSignal<String>,
    entity_types: ReadSignal<String>,
    set_entity_types: WriteSignal<String>,
    source_modules: ReadSignal<String>,
    set_source_modules: WriteSignal<String>,
    statuses: ReadSignal<String>,
    set_statuses: WriteSignal<String>,
    category_ids: ReadSignal<String>,
    set_category_ids: WriteSignal<String>,
    category_options: Vec<SearchCatalogFilterOption>,
    attribute_code: ReadSignal<String>,
    set_attribute_code: WriteSignal<String>,
    attribute_options: Vec<SearchCatalogFilterOption>,
    attribute_values: ReadSignal<String>,
    set_attribute_values: WriteSignal<String>,
    attribute_min: ReadSignal<String>,
    set_attribute_min: WriteSignal<String>,
    attribute_max: ReadSignal<String>,
    set_attribute_max: WriteSignal<String>,
    sort_attribute_code: ReadSignal<String>,
    set_sort_attribute_code: WriteSignal<String>,
    sort_desc: ReadSignal<bool>,
    set_sort_desc: WriteSignal<bool>,
    ranking_profile: ReadSignal<String>,
    set_ranking_profile: WriteSignal<String>,
    preset_key: ReadSignal<String>,
    set_preset_key: WriteSignal<String>,
    filter_presets: Resource<Result<Vec<SearchFilterPresetPayload>, transport::TransportError>>,
    preview: Signal<Option<SearchPreviewPayload>>,
    preview_error: Signal<Option<String>>,
    busy: Signal<bool>,
    run_preview: Callback<bool>,
) -> impl IntoView {
    let locale = ui_locale.clone();
    let locale_ref = locale.as_deref();
    let profile_balanced = t(locale_ref, "search.profile.balanced", "balanced");
    let profile_exact = t(locale_ref, "search.profile.exact", "exact");
    let profile_fresh = t(locale_ref, "search.profile.fresh", "fresh");
    let profile_catalog = t(locale_ref, "search.profile.catalog", "catalog");
    let profile_content = t(locale_ref, "search.profile.content", "content");
    let auto_label = t(locale_ref, "search.common.auto", "auto");
    let running_label = t(locale_ref, "search.action.running", "Running...");
    let run_preview_label = t(locale_ref, "search.action.runPreview", "Run FTS Preview");
    let title_label = t(locale_ref, "search.playground.title", "Search Preview");
    let subtitle_label = t(
        locale_ref,
        "search.playground.subtitle",
        "Runs the current PostgreSQL FTS preview path over rustok-search documents.",
    );
    let query_label = t(locale_ref, "search.playground.query", "Query");
    let filter_preset_label = t(
        locale_ref,
        "search.playground.filterPreset",
        "Filter preset",
    );
    let load_presets_error_label = t(
        locale_ref,
        "search.error.loadPresets",
        "Failed to load presets",
    );
    let ranking_profile_label = t(
        locale_ref,
        "search.playground.rankingProfile",
        "Ranking profile",
    );
    let entity_types_label = t(
        locale_ref,
        "search.playground.entityTypes",
        "Entity types (CSV)",
    );
    let source_modules_label = t(
        locale_ref,
        "search.playground.sourceModules",
        "Source modules (CSV)",
    );
    let statuses_label = t(locale_ref, "search.playground.statuses", "Statuses (CSV)");
    let channel_id_label = t(locale_ref, "search.playground.channelId", "Channel ID");
    let category_ids_label = t(
        locale_ref,
        "search.playground.categoryIds",
        "Category IDs (CSV)",
    );
    let attribute_code_label = t(
        locale_ref,
        "search.playground.attributeCode",
        "Attribute code",
    );
    let attribute_values_label = t(
        locale_ref,
        "search.playground.attributeValues",
        "Attribute values (CSV)",
    );
    let attribute_min_label = t(locale_ref, "search.playground.attributeMin", "Minimum");
    let attribute_max_label = t(locale_ref, "search.playground.attributeMax", "Maximum");
    let sort_attribute_label = t(
        locale_ref,
        "search.playground.sortAttribute",
        "Sort attribute code",
    );
    let sort_desc_label = t(locale_ref, "search.playground.sortDesc", "Descending order");
    let empty_label = t(
        locale_ref,
        "search.playground.empty",
        "Run a preview query to inspect FTS results, facets, and effective engine output.",
    );
    let auto_label_for_presets = auto_label.clone();
    let auto_label_for_ranking = auto_label.clone();
    let preview_labels = StoredValue::new(search_preview_labels(locale_ref));
    view! { <section class="grid gap-6 xl:grid-cols-[minmax(0,22rem)_minmax(0,1fr)]">
        <form class="space-y-4 rounded-2xl border border-border bg-card p-6 shadow-sm" on:submit=move |ev: SubmitEvent| { ev.prevent_default(); run_preview.run(true); }>
            <div class="space-y-1"><h2 class="text-lg font-semibold text-card-foreground">{title_label}</h2><p class="text-sm text-muted-foreground">{subtitle_label}</p></div>
            <label class="block space-y-2"><span class="text-sm font-medium text-card-foreground">{query_label}</span><input type="text" class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=query on:input=move |ev| set_query.set(event_target_value(&ev)) /></label>
            <label class="block space-y-2"><span class="text-sm font-medium text-card-foreground">{channel_id_label}</span><input type="text" class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=channel_id on:input=move |ev| set_channel_id.set(event_target_value(&ev)) /></label>
            <label class="block space-y-2">
                <span class="text-sm font-medium text-card-foreground">{filter_preset_label}</span>
                <Suspense fallback=move || view! { <div class="h-10 animate-pulse rounded-lg bg-muted"></div> }>
                    {move || filter_presets.get().map(|result| match result {
                        Ok(presets) => view! {
                            <select class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=preset_key on:change=move |ev| set_preset_key.set(event_target_value(&ev))>
                                <option value="">{auto_label_for_presets.clone()}</option>
                                {presets.into_iter().map(|preset| view! { <option value=preset.key.clone()>{preset.label}</option> }).collect_view()}
                            </select>
                        }.into_any(),
                        Err(err) => view! { <div class="rounded-lg border border-destructive/30 bg-destructive/10 px-3 py-2 text-xs text-destructive">{core::error_with_context(load_presets_error_label.as_str(), &err.to_string())}</div> }.into_any(),
                    })}
                </Suspense>
            </label>
            <label class="block space-y-2">
                <span class="text-sm font-medium text-card-foreground">{ranking_profile_label}</span>
                <select class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=ranking_profile on:change=move |ev| set_ranking_profile.set(event_target_value(&ev))>
                    <option value="">{auto_label_for_ranking}</option>
                    <option value="balanced">{profile_balanced}</option>
                    <option value="exact">{profile_exact}</option>
                    <option value="fresh">{profile_fresh}</option>
                    <option value="catalog">{profile_catalog}</option>
                    <option value="content">{profile_content}</option>
                </select>
            </label>
            <label class="block space-y-2"><span class="text-sm font-medium text-card-foreground">{entity_types_label}</span><input type="text" class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=entity_types on:input=move |ev| set_entity_types.set(event_target_value(&ev)) /></label>
            <label class="block space-y-2"><span class="text-sm font-medium text-card-foreground">{source_modules_label}</span><input type="text" class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=source_modules on:input=move |ev| set_source_modules.set(event_target_value(&ev)) /></label>
            <label class="block space-y-2"><span class="text-sm font-medium text-card-foreground">{statuses_label}</span><input type="text" class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=statuses on:input=move |ev| set_statuses.set(event_target_value(&ev)) /></label>
            <label class="block space-y-2"><span class="text-sm font-medium text-card-foreground">{category_ids_label}</span><input type="text" class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=category_ids list=(!category_options.is_empty()).then_some("search-admin-category-options") on:input=move |ev| set_category_ids.set(event_target_value(&ev)) /><CatalogFilterOptions id="search-admin-category-options" options=category_options.clone() /></label>
            <div class="rounded-lg border border-border bg-muted/20 p-3">
                <div class="grid gap-3">
                    <label class="block space-y-2"><span class="text-sm font-medium text-card-foreground">{attribute_code_label}</span><input type="text" class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=attribute_code list=(!attribute_options.is_empty()).then_some("search-admin-attribute-options") on:input=move |ev| set_attribute_code.set(event_target_value(&ev)) /><CatalogFilterOptions id="search-admin-attribute-options" options=attribute_options.clone() /></label>
                    <label class="block space-y-2"><span class="text-sm font-medium text-card-foreground">{attribute_values_label}</span><input type="text" class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=attribute_values on:input=move |ev| set_attribute_values.set(event_target_value(&ev)) /></label>
                    <div class="grid gap-3 sm:grid-cols-2">
                        <label class="block space-y-2"><span class="text-sm font-medium text-card-foreground">{attribute_min_label}</span><input type="text" class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=attribute_min on:input=move |ev| set_attribute_min.set(event_target_value(&ev)) /></label>
                        <label class="block space-y-2"><span class="text-sm font-medium text-card-foreground">{attribute_max_label}</span><input type="text" class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=attribute_max on:input=move |ev| set_attribute_max.set(event_target_value(&ev)) /></label>
                    </div>
                </div>
            </div>
            <label class="block space-y-2"><span class="text-sm font-medium text-card-foreground">{sort_attribute_label}</span><input type="text" class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=sort_attribute_code list=(!attribute_options.is_empty()).then_some("search-admin-sort-attribute-options") on:input=move |ev| set_sort_attribute_code.set(event_target_value(&ev)) /><CatalogFilterOptions id="search-admin-sort-attribute-options" options=attribute_options.clone() /></label>
            <label class="flex items-center gap-2 text-sm font-medium text-card-foreground"><input type="checkbox" prop:checked=sort_desc on:change=move |ev| set_sort_desc.set(event_target_checked(&ev)) /><span>{sort_desc_label}</span></label>
            <Show when=move || preview_error.get().is_some()><div role="alert" class="rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">{move || preview_error.get().unwrap_or_default()}</div></Show>
            <button type="submit" class="inline-flex w-full items-center justify-center rounded-lg bg-primary px-4 py-2 text-sm font-medium text-primary-foreground transition hover:bg-primary/90 disabled:opacity-50" disabled=move || busy.get()>{move || if busy.get() { running_label.clone() } else { run_preview_label.clone() }}</button>
        </form>
        <div class="space-y-6">
            <Show when=move || preview.get().is_some() fallback=move || view! { <div class="rounded-2xl border border-dashed border-border bg-card p-10 text-center text-sm text-muted-foreground shadow-sm">{empty_label.clone()}</div> }>
                {move || {
                    let labels = preview_labels.get_value();
                    preview
                        .get()
                        .map(|payload| preview_panel(payload, labels))
                }}
            </Show>
        </div>
    </section> }
}

fn search_preview_labels(locale_ref: Option<&str>) -> core::SearchPreviewLabels {
    core::SearchPreviewLabels {
        title: t(locale_ref, "search.preview.title", "Preview Results"),
        summary_template: t(
            locale_ref,
            "search.preview.summary",
            "{total} results in {took_ms} ms via {engine} ({ranking_profile})",
        ),
        preset_template: t(locale_ref, "search.preview.preset", "preset = {preset}"),
        none_label: t(locale_ref, "search.common.none", "none"),
        no_snippet: t(
            locale_ref,
            "search.preview.noSnippet",
            "No snippet returned.",
        ),
        no_target_url: t(
            locale_ref,
            "search.preview.noTargetUrl",
            "No target URL is available for this result yet.",
        ),
        open_result: t(locale_ref, "search.preview.openResult", "Open result"),
    }
}

fn document_playground(
    route: BTreeMap<String, String>,
    ui_locale: Option<String>,
    action: String,
    category_options: Vec<SearchCatalogFilterOption>,
    attribute_options: Vec<SearchCatalogFilterOption>,
) -> impl IntoView {
    let token = rustok_auth_ui::ui::leptos::hooks::use_token().get_untracked();
    let tenant = rustok_auth_ui::ui::leptos::hooks::use_tenant().get_untracked();
    let locale = ui_locale.as_deref();
    let labels = StoredValue::new(search_preview_labels(locale));
    let error = t(
        locale,
        "search.error.preview",
        "Failed to run search preview",
    );
    let invalid = t(
        locale,
        "search.playground.invalidFilters",
        "Check the filter values and provide an attribute code for attribute values or bounds.",
    );
    let empty = t(
        locale,
        "search.playground.empty",
        "Run a preview query to inspect FTS results.",
    );
    let title = t(locale, "search.playground.title", "Search Preview");
    let query_label = t(locale, "search.playground.query", "Query");
    let submit = t(locale, "search.action.runPreview", "Run FTS Preview");
    let hint = t(
        locale,
        "search.playground.documentHint",
        "Filters are saved in the address. An empty query previews matching documents.",
    );
    let preset_label = t(locale, "search.playground.filterPreset", "Filter preset");
    let ranking_label = t(
        locale,
        "search.playground.rankingProfile",
        "Ranking profile",
    );
    let presets_error = t(locale, "search.error.loadPresets", "Failed to load presets");
    let sort_label = t(locale, "search.playground.sortDesc", "Descending order");
    let input = core::preview_route_input(&route, None);
    let query = input.query.to_string();
    let preset = input.preset_key.to_string();
    let ranking = input.ranking_profile.to_string();
    let sort_desc = input.sort_desc;
    let (sort_desc_state, set_sort_desc_state) = signal(sort_desc);
    let valid = core::preview_route_valid(&route);
    let fields = [
        (
            AdminQueryKey::ChannelId,
            "search.playground.channelId",
            "Channel ID",
            None,
        ),
        (
            AdminQueryKey::EntityTypes,
            "search.playground.entityTypes",
            "Entity types (CSV)",
            None,
        ),
        (
            AdminQueryKey::SourceModules,
            "search.playground.sourceModules",
            "Source modules (CSV)",
            None,
        ),
        (
            AdminQueryKey::Statuses,
            "search.playground.statuses",
            "Statuses (CSV)",
            None,
        ),
        (
            AdminQueryKey::CategoryIds,
            "search.playground.categoryIds",
            "Category IDs (CSV)",
            Some("search-admin-category-options"),
        ),
        (
            AdminQueryKey::AttributeCode,
            "search.playground.attributeCode",
            "Attribute code",
            Some("search-admin-attribute-options"),
        ),
        (
            AdminQueryKey::AttributeValues,
            "search.playground.attributeValues",
            "Attribute values (CSV)",
            None,
        ),
        (
            AdminQueryKey::AttributeMin,
            "search.playground.attributeMin",
            "Minimum",
            None,
        ),
        (
            AdminQueryKey::AttributeMax,
            "search.playground.attributeMax",
            "Maximum",
            None,
        ),
        (
            AdminQueryKey::SortAttributeCode,
            "search.playground.sortAttribute",
            "Sort attribute code",
            Some("search-admin-attribute-options"),
        ),
    ]
    .into_iter()
    .map(|(key, label, fallback, list)| {
        let value = route.get(key.as_str()).cloned().unwrap_or_default();
        (
            key.as_str(),
            t(locale, label, fallback),
            value,
            list.map(str::to_owned),
        )
    })
    .collect::<Vec<_>>();
    let presets_token = token.clone();
    let presets_tenant = tenant.clone();
    let presets = Resource::new_blocking(
        move || (presets_token.clone(), presets_tenant.clone()),
        move |(token, tenant)| async move {
            transport::fetch_filter_presets(
                UiTransportPath::Graphql,
                token,
                tenant,
                "search_preview",
            )
            .await
            .map_err(|_| {
                tracing::warn!("Search document presets failed");
            })
        },
    );
    let result = Resource::new_blocking(
        move || {
            (
                route.clone(),
                token.clone(),
                tenant.clone(),
                ui_locale.clone(),
            )
        },
        move |(route, token, tenant, locale)| async move {
            if route.is_empty() || !core::preview_route_valid(&route) {
                return None;
            }
            let request =
                core::build_search_preview_request(core::preview_route_input(&route, locale));
            Some(
                transport::fetch_search_preview(
                    UiTransportPath::Graphql,
                    token,
                    tenant,
                    request.query,
                    request.locale,
                    request.ranking_profile,
                    request.preset_key,
                    request.filters,
                )
                .await
                .map_err(|_| {
                    tracing::warn!("Search document preview failed");
                }),
            )
        },
    );
    view! {
        <section class="grid gap-6 xl:grid-cols-[minmax(0,22rem)_minmax(0,1fr)]">
            <DocumentForm method=DocumentFormMethod::Get action=action class="space-y-4 rounded-2xl border border-border bg-card p-6">
                <h2 class="text-lg font-semibold">{title}</h2>
                <p class="text-sm text-muted-foreground">{hint}</p>
                <input type="hidden" name=AdminQueryKey::RunPreview.as_str() value="1" />
                <FormField name=AdminQueryKey::Query.as_str()>
                    <FormLabel>{query_label}</FormLabel>
                    <FormInput input_type="search" value=Signal::derive(move || query.clone()) />
                </FormField>
                <FormField name=AdminQueryKey::PresetKey.as_str()>
                    <FormLabel>{preset_label}</FormLabel>
                    <FormInput value=Signal::derive(move || preset.clone()) list=Some("search-admin-preset-options".to_string()) />
                </FormField>
                <Suspense fallback=|| ()>
                    {move || presets.get().map(|result| match result {
                        Ok(options) => view! {
                            <datalist id="search-admin-preset-options">
                                {options.into_iter().map(|option| view! { <option value=option.key>{option.label}</option> }).collect_view()}
                            </datalist>
                        }.into_any(),
                        Err(()) => view! { <p role="status" class="text-xs text-muted-foreground">{presets_error.clone()}</p> }.into_any(),
                    })}
                </Suspense>
                <FormField name=AdminQueryKey::RankingProfile.as_str()>
                    <FormLabel>{ranking_label}</FormLabel>
                    <FormInput value=Signal::derive(move || ranking.clone()) list=Some("search-admin-ranking-options".to_string()) />
                </FormField>
                <datalist id="search-admin-ranking-options">
                    {["balanced", "exact", "fresh", "catalog", "content"].into_iter()
                        .map(|value| view! { <option value=value></option> }).collect_view()}
                </datalist>
                {fields.into_iter().map(|(name, label, value, list)| view! {
                    <FormField name=name>
                        <FormLabel>{label}</FormLabel>
                        <FormInput value=Signal::derive(move || value.clone()) list=list />
                    </FormField>
                }).collect_view()}
                <CatalogFilterOptions id="search-admin-category-options" options=category_options />
                <CatalogFilterOptions id="search-admin-attribute-options" options=attribute_options />
                <FormCheckbox
                    checked=Signal::derive(move || sort_desc_state.get())
                    name=AdminQueryKey::SortDesc.as_str()
                    value="true"
                    on_change=Callback::new(move |checked| set_sort_desc_state.set(checked))
                    label=sort_label
                />
                <SubmitButton full_width=true>{submit}</SubmitButton>
            </DocumentForm>
            <div class="min-w-0">
                <Suspense fallback=|| view! { <div aria-busy="true" class="h-20 animate-pulse rounded-lg bg-muted"></div> }>
                    {move || result.get().map(|result| match result {
                        Some(Ok(payload)) => preview_panel(payload, labels.get_value()).into_any(),
                        Some(Err(())) => view! { <p role="alert" class="text-sm text-destructive">{error.clone()}</p> }.into_any(),
                        None if !valid => view! { <p role="alert" class="text-sm text-destructive">{invalid.clone()}</p> }.into_any(),
                        None => view! { <p class="text-sm text-muted-foreground">{empty.clone()}</p> }.into_any(),
                    })}
                </Suspense>
            </div>
        </section>
    }
}

#[component]
fn CatalogFilterOptions(
    id: &'static str,
    options: Vec<SearchCatalogFilterOption>,
) -> impl IntoView {
    let option_nodes = if options.is_empty() {
        ().into_any()
    } else {
        view! {
            <datalist id=id>
                {options.into_iter().map(|option| view! { <option value=option.value>{option.label}</option> }).collect_view()}
            </datalist>
        }
        .into_any()
    };

    view! { {option_nodes} }
}

fn analytics_view(
    ui_locale: Option<String>,
    diagnostics: SearchDiagnosticsPayload,
    lagging_documents: Resource<
        Result<Vec<LaggingSearchDocumentPayload>, transport::TransportError>,
    >,
    consistency_issues: Resource<
        Result<Vec<SearchConsistencyIssuePayload>, transport::TransportError>,
    >,
    search_analytics: Resource<Result<SearchAnalyticsPayload, transport::TransportError>>,
) -> impl IntoView {
    let locale = ui_locale.clone();
    let locale_ref = locale.as_deref();
    let analytics_title = t(locale_ref, "search.analytics.title", "Search Analytics");
    let analytics_subtitle = t(
        locale_ref,
        "search.analytics.subtitle",
        "CTR, abandonment, zero-result, slow-query analysis, and query-intelligence candidates over the recent query log window.",
    );
    let load_analytics_error = t(
        locale_ref,
        "search.error.loadAnalytics",
        "Failed to load search analytics",
    );
    let lagging_title = t(
        locale_ref,
        "search.analytics.laggingTitle",
        "Lagging Documents",
    );
    let lagging_subtitle = t(
        locale_ref,
        "search.analytics.laggingSubtitle",
        "Raw diagnostics for the most stale documents in search storage.",
    );
    let load_lagging_error = t(
        locale_ref,
        "search.error.loadLagging",
        "Failed to load lagging search diagnostics",
    );
    let consistency_title = t(
        locale_ref,
        "search.analytics.consistencyTitle",
        "Consistency Issues",
    );
    let consistency_subtitle = t(
        locale_ref,
        "search.analytics.consistencySubtitle",
        "Missing projections and orphaned search documents compared to current content/product source state.",
    );
    let load_consistency_error = t(
        locale_ref,
        "search.error.loadConsistency",
        "Failed to load search consistency diagnostics",
    );
    let diagnostics_locale = ui_locale.clone();
    let analytics_panel_locale = ui_locale.clone();
    let lagging_table_locale = ui_locale.clone();
    let consistency_table_locale = ui_locale.clone();
    view! {
        <section class="space-y-6">
            <div class="grid gap-4 md:grid-cols-2 xl:grid-cols-6 2xl:grid-cols-7">
                <DiagnosticsCard diagnostics=diagnostics.clone() ui_locale=diagnostics_locale />
                <InfoCard title=t(locale_ref, "search.analytics.laggingDocs.title", "Lagging docs") value=diagnostics.stale_documents.to_string() detail=t(locale_ref, "search.analytics.laggingDocs.detail", "Documents where projection timestamps are behind source updates.") />
                <InfoCard title=t(locale_ref, "search.analytics.missingDocs.title", "Missing docs") value=diagnostics.missing_documents.to_string() detail=t(locale_ref, "search.analytics.missingDocs.detail", "Expected projection rows that are absent from search storage.") />
                <InfoCard title=t(locale_ref, "search.analytics.orphanedDocs.title", "Orphaned docs") value=diagnostics.orphaned_documents.to_string() detail=t(locale_ref, "search.analytics.orphanedDocs.detail", "Projection rows without a matching content/product source row.") />
                <InfoCard title=t(locale_ref, "search.analytics.maxLag.title", "Max lag") value=core::format_seconds(diagnostics.max_lag_seconds) detail=t(locale_ref, "search.analytics.maxLag.detail", "Largest observed lag in seconds.") />
                <InfoCard title=t(locale_ref, "search.analytics.newestIndexed.title", "Newest indexed") value=core::value_or_fallback(diagnostics.newest_indexed_at, t(locale_ref, "search.common.notIndexedYet", "not indexed yet").as_str()) detail=t(locale_ref, "search.analytics.newestIndexed.detail", "Most recent index write in rustok-search storage.") />
                <InfoCard title=t(locale_ref, "search.analytics.oldestIndexed.title", "Oldest indexed") value=core::value_or_fallback(diagnostics.oldest_indexed_at, t(locale_ref, "search.common.notIndexedYet", "not indexed yet").as_str()) detail=t(locale_ref, "search.analytics.oldestIndexed.detail", "Oldest surviving indexed document timestamp.") />
            </div>
            <section class="rounded-2xl border border-border bg-card p-6 shadow-sm">
                <div class="space-y-1">
                    <h2 class="text-lg font-semibold text-card-foreground">{analytics_title}</h2>
                    <p class="text-sm text-muted-foreground">{analytics_subtitle}</p>
                </div>
                <div class="mt-5">
                    <Suspense fallback=move || view! { <div class="h-24 animate-pulse rounded-xl bg-muted"></div> }>
                        {move || search_analytics.get().map(|result| match result {
                            Ok(analytics) => analytics_panel(analytics, analytics_panel_locale.clone()).into_any(),
                            Err(err) => view! { <div class="rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">{core::error_with_context(load_analytics_error.as_str(), &err.to_string())}</div> }.into_any(),
                        })}
                    </Suspense>
                </div>
            </section>
            <section class="rounded-2xl border border-border bg-card p-6 shadow-sm">
                <div class="space-y-1"><h2 class="text-lg font-semibold text-card-foreground">{lagging_title}</h2><p class="text-sm text-muted-foreground">{lagging_subtitle}</p></div>
                <div class="mt-5">
                    <Suspense fallback=move || view! { <div class="h-24 animate-pulse rounded-xl bg-muted"></div> }>
                        {move || lagging_documents.get().map(|result| match result {
                            Ok(rows) => lagging_table(rows, lagging_table_locale.clone()).into_any(),
                            Err(err) => view! { <div class="rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">{core::error_with_context(load_lagging_error.as_str(), &err.to_string())}</div> }.into_any(),
                        })}
                    </Suspense>
                </div>
            </section>
            <section class="rounded-2xl border border-border bg-card p-6 shadow-sm">
                <div class="space-y-1"><h2 class="text-lg font-semibold text-card-foreground">{consistency_title}</h2><p class="text-sm text-muted-foreground">{consistency_subtitle}</p></div>
                <div class="mt-5">
                    <Suspense fallback=move || view! { <div class="h-24 animate-pulse rounded-xl bg-muted"></div> }>
                        {move || consistency_issues.get().map(|result| match result {
                            Ok(rows) => consistency_table(rows, consistency_table_locale.clone()).into_any(),
                            Err(err) => view! { <div class="rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">{core::error_with_context(load_consistency_error.as_str(), &err.to_string())}</div> }.into_any(),
                        })}
                    </Suspense>
                </div>
            </section>
        </section>
    }
}

fn analytics_panel(analytics: SearchAnalyticsPayload, ui_locale: Option<String>) -> impl IntoView {
    let locale = ui_locale.as_deref();
    let summary = core::build_search_analytics_summary_view_model(&analytics.summary);
    view! {
        <div class="space-y-6">
            <div class="grid gap-4 md:grid-cols-2 xl:grid-cols-5">
                <InfoCard title=t(locale, "search.analytics.summary.window.title", "Window") value=summary.window detail=t(locale, "search.analytics.summary.window.detail", "Rolling analytics lookback window.") />
                <InfoCard title=t(locale, "search.analytics.summary.queries.title", "Queries") value=summary.total_queries detail=t(locale, "search.analytics.summary.queries.detail", "All logged search queries in the current window.") />
                <InfoCard title=t(locale, "search.analytics.summary.ctr.title", "CTR") value=summary.click_through_rate detail=t(locale, "search.analytics.summary.ctr.detail", "Share of eligible successful queries that received at least one click.") />
                <InfoCard title=t(locale, "search.analytics.summary.abandonment.title", "Abandonment") value=summary.abandonment_rate detail=t(locale, "search.analytics.summary.abandonment.detail", "Eligible successful queries that ended without any tracked click.") />
                <InfoCard title=t(locale, "search.analytics.summary.zeroResultRate.title", "Zero-result rate") value=summary.zero_result_rate detail=t(locale, "search.analytics.summary.zeroResultRate.detail", "Share of successful queries that returned no results.") />
            </div>
            <div class="grid gap-4 md:grid-cols-2 xl:grid-cols-5">
                <InfoCard title=t(locale, "search.analytics.summary.avgLatency.title", "Avg latency") value=summary.avg_took_ms detail=t(locale, "search.analytics.summary.avgLatency.detail", "Average PostgreSQL search execution time.") />
                <InfoCard title=t(locale, "search.analytics.summary.slowQueryRate.title", "Slow-query rate") value=summary.slow_query_rate detail=t(locale, "search.analytics.summary.slowQueryRate.detail", "Share of successful queries at or above the current slow-query threshold.") />
                <InfoCard title=t(locale, "search.analytics.summary.totalClicks.title", "Total clicks") value=summary.total_clicks detail=t(locale, "search.analytics.summary.totalClicks.detail", "All tracked result clicks in the current window.") />
                <InfoCard title=t(locale, "search.analytics.summary.abandonedQueries.title", "Abandoned queries") value=summary.abandonment_queries detail=t(locale, "search.analytics.summary.abandonedQueries.detail", "Successful queries older than the click-eval window with no clicks.") />
                <InfoCard title=t(locale, "search.analytics.summary.uniqueQueries.title", "Unique queries") value=summary.unique_queries detail=t(locale, "search.analytics.summary.uniqueQueries.detail", "Distinct normalized queries observed in the window.") />
            </div>
            <div class="grid gap-6 xl:grid-cols-2">
                <section class="rounded-xl border border-border bg-background p-4">
                    <div class="space-y-1">
                        <h3 class="text-base font-semibold text-card-foreground">{t(locale, "search.analytics.topQueries.title", "Top Queries")}</h3>
                        <p class="text-sm text-muted-foreground">{t(locale, "search.analytics.topQueries.subtitle", "Most frequent successful queries across admin and storefront search.")}</p>
                    </div>
                    <div class="mt-4">{analytics_rows_table(analytics.top_queries, t(locale, "search.analytics.topQueries.empty", "No successful queries recorded yet."), ui_locale.clone())}</div>
                </section>
                <section class="rounded-xl border border-border bg-background p-4">
                    <div class="space-y-1">
                        <h3 class="text-base font-semibold text-card-foreground">{t(locale, "search.analytics.zeroResultQueries.title", "Zero-Result Queries")}</h3>
                        <p class="text-sm text-muted-foreground">{t(locale, "search.analytics.zeroResultQueries.subtitle", "Queries that repeatedly return nothing and are likely candidates for synonyms, redirects, or content gaps.")}</p>
                    </div>
                    <div class="mt-4">{analytics_rows_table(analytics.zero_result_queries, t(locale, "search.analytics.zeroResultQueries.empty", "No zero-result queries recorded in the current window."), ui_locale.clone())}</div>
                </section>
            </div>
            <div class="grid gap-6 xl:grid-cols-2">
                <section class="rounded-xl border border-border bg-background p-4">
                    <div class="space-y-1">
                        <h3 class="text-base font-semibold text-card-foreground">{t(locale, "search.analytics.slowQueries.title", "Slow Queries")}</h3>
                        <p class="text-sm text-muted-foreground">{t(locale, "search.analytics.slowQueries.subtitle", "Queries whose average execution time meets or exceeds the current slow-query threshold.")}</p>
                    </div>
                    <div class="mt-4">{analytics_rows_table(analytics.slow_queries, t(locale, "search.analytics.slowQueries.empty", "No slow queries detected in the current window."), ui_locale.clone())}</div>
                </section>
                <section class="rounded-xl border border-border bg-background p-4">
                    <div class="space-y-1">
                        <h3 class="text-base font-semibold text-card-foreground">{t(locale, "search.analytics.lowCtrQueries.title", "Low CTR Queries")}</h3>
                        <p class="text-sm text-muted-foreground">{t(locale, "search.analytics.lowCtrQueries.subtitle", "Frequent queries whose result sets are not attracting clicks.")}</p>
                    </div>
                    <div class="mt-4">{analytics_rows_table(analytics.low_ctr_queries, t(locale, "search.analytics.lowCtrQueries.empty", "No low-CTR queries detected in the current window."), ui_locale.clone())}</div>
                </section>
                <section class="rounded-xl border border-border bg-background p-4">
                    <div class="space-y-1">
                        <h3 class="text-base font-semibold text-card-foreground">{t(locale, "search.analytics.abandonmentQueries.title", "Abandonment Queries")}</h3>
                        <p class="text-sm text-muted-foreground">{t(locale, "search.analytics.abandonmentQueries.subtitle", "Successful queries that tend to end without any click.")} </p>
                    </div>
                    <div class="mt-4">{analytics_rows_table(analytics.abandonment_queries, t(locale, "search.analytics.abandonmentQueries.empty", "No abandoned high-volume queries detected in the current window."), ui_locale.clone())}</div>
                </section>
            </div>
            <section class="rounded-xl border border-border bg-background p-4">
                <div class="space-y-1">
                    <h3 class="text-base font-semibold text-card-foreground">{t(locale, "search.analytics.intelligence.title", "Query Intelligence")}</h3>
                    <p class="text-sm text-muted-foreground">{t(locale, "search.analytics.intelligence.subtitle", "Queries that most likely need synonyms, redirects, pinning, or ranking adjustments.")}</p>
                </div>
                <div class="mt-4">{intelligence_table(analytics.intelligence_candidates, ui_locale.clone())}</div>
            </section>
        </div>
    }
}

fn preview_panel(
    payload: SearchPreviewPayload,
    labels: core::SearchPreviewLabels,
) -> impl IntoView {
    let view_model = core::build_search_preview_view_model(payload, &labels);
    view! { <section class="rounded-2xl border border-border bg-card p-6 shadow-sm">
        <div><h2 class="text-lg font-semibold text-card-foreground">{view_model.title}</h2><p class="text-sm text-muted-foreground">{view_model.summary}</p><p class="mt-2 text-xs text-muted-foreground">{view_model.preset}</p></div>
        <div class="mt-5 grid gap-4 lg:grid-cols-3">{view_model.facets.iter().map(|facet| view! { <FacetCard facet=facet.clone() /> }).collect_view()}</div>
        <div class="mt-6 space-y-3">{view_model.items.into_iter().enumerate().map(|(index, item)| view! {
            <article class="rounded-xl border border-border bg-background p-4">
                <div class="flex flex-wrap items-center gap-2 text-xs font-medium uppercase tracking-[0.16em] text-muted-foreground"><span>{item.source_label}</span><span>"|"</span><span>{item.score_label}</span></div>
                <h3 class="mt-2 text-base font-semibold text-card-foreground">{item.title}</h3>
                <p class="mt-2 text-sm text-muted-foreground">{item.snippet}</p>
                {preview_result_action(view_model.query_log_id.clone(), item.id, item.url, index, labels.clone())}
            </article>
        }).collect_view()}</div>
    </section> }
}

fn analytics_rows_table(
    rows: Vec<crate::model::SearchAnalyticsQueryRowPayload>,
    empty_message: String,
    ui_locale: Option<String>,
) -> impl IntoView {
    let locale = ui_locale.as_deref();
    let is_ru = locale.map(|l| l.starts_with("ru")).unwrap_or(false);
    let all_rows = core::build_search_analytics_query_row_view_models(rows);
    if all_rows.is_empty() {
        return view! { <div class="rounded-xl border border-dashed border-border p-10 text-center text-sm text-muted-foreground">{empty_message}</div> }.into_any();
    }

    let columns = core::search_analytics_query_grid_columns(locale);
    let search = RwSignal::new(String::new());
    let filters = RwSignal::new(ColumnFilters::new());
    let selection = RwSignal::new(RowSelection::new());
    let pagination = RwSignal::new(GridPagination::new(1, 10, all_rows.len() as u64));

    let rows_clone = all_rows.clone();
    let filtered_rows = Memo::new({
        let rows = rows_clone.clone();
        move |_| {
            let s_val = search.get();
            let search_term = if s_val.trim().is_empty() {
                None
            } else {
                Some(s_val.as_str())
            };
            let list = core::filter_search_analytics_queries(&rows, &filters.get(), search_term);
            pagination.update(|p| p.total = list.len() as u64);
            list
        }
    });

    let paged_rows = Memo::new(move |_| {
        let list = filtered_rows.get();
        let p = pagination.get();
        let start = (p.page.saturating_sub(1)) * p.page_size;
        list.into_iter()
            .skip(start)
            .take(p.page_size)
            .collect::<Vec<_>>()
    });

    let on_filters_change = Callback::new(move |new_filters: ColumnFilters| {
        filters.set(new_filters);
    });

    let cell_renderer = Callback::new(
        move |(row, col_id): (core::SearchAnalyticsQueryRowViewModel, String)| {
            match col_id.as_str() {
            "query" => view! { <span class="font-medium text-card-foreground">{row.query}</span> }.into_any(),
            "hits" => view! { <span class="text-xs text-muted-foreground">{row.hits}</span> }.into_any(),
            "zero_result_hits" => view! { <span class="text-xs text-muted-foreground">{row.zero_result_hits}</span> }.into_any(),
            "clicks" => view! { <span class="text-xs text-muted-foreground">{row.clicks}</span> }.into_any(),
            "ctr" => view! { <span class="text-xs text-muted-foreground">{row.click_through_rate}</span> }.into_any(),
            "abandonment" => view! { <span class="text-xs text-muted-foreground">{row.abandonment_rate}</span> }.into_any(),
            "avg_latency" => view! { <span class="text-xs text-muted-foreground">{row.avg_took_ms}</span> }.into_any(),
            "avg_results" => view! { <span class="text-xs text-muted-foreground">{row.avg_results}</span> }.into_any(),
            "last_seen" => view! { <span class="text-xs text-muted-foreground">{row.last_seen_at}</span> }.into_any(),
            _ => ().into_any(),
        }
        },
    );

    view! {
        <div class="space-y-3">
            <div class="flex flex-col sm:flex-row gap-3">
                <div class="flex-1">
                    <input
                        type="text"
                        placeholder={if is_ru { "Поиск по запросам..." } else { "Search queries..." }}
                        class="w-full px-3 py-1.5 border rounded-xl shadow-sm focus:ring-primary focus:border-primary text-sm bg-background border-border text-foreground placeholder:text-muted-foreground"
                        prop:value=move || search.get()
                        on:input=move |ev| search.set(event_target_value(&ev))
                    />
                </div>
            </div>

            <DataGrid
                aria_label=t(locale, "search.analytics.queriesTable", "Query analytics")
                columns=columns
                data=Signal::derive(move || paged_rows.get())
                key_fn=|row: &core::SearchAnalyticsQueryRowViewModel| row.query.clone()
                cell_renderer=cell_renderer
                empty_message=empty_message
                selection=selection
                pagination=pagination
                filters=filters
                on_filter_change=on_filters_change
                on_row_click=Callback::new(|_| ())
            />
        </div>
    }
    .into_any()
}

fn intelligence_table(
    rows: Vec<crate::model::SearchAnalyticsInsightRowPayload>,
    ui_locale: Option<String>,
) -> impl IntoView {
    let locale = ui_locale.as_deref();
    let is_ru = locale.map(|l| l.starts_with("ru")).unwrap_or(false);
    let all_rows = core::build_search_analytics_insight_row_view_models(rows);
    let empty_message = t(
        locale,
        "search.analytics.intelligence.empty",
        "No query-intelligence candidates surfaced in the current window.",
    )
    .to_string();
    if all_rows.is_empty() {
        return view! { <div class="rounded-xl border border-dashed border-border p-10 text-center text-sm text-muted-foreground">{empty_message}</div> }.into_any();
    }

    let columns = core::search_analytics_insight_grid_columns(locale);
    let search = RwSignal::new(String::new());
    let filters = RwSignal::new(ColumnFilters::new());
    let selection = RwSignal::new(RowSelection::new());
    let pagination = RwSignal::new(GridPagination::new(1, 10, all_rows.len() as u64));

    let rows_clone = all_rows.clone();
    let filtered_rows = Memo::new({
        let rows = rows_clone.clone();
        move |_| {
            let s_val = search.get();
            let search_term = if s_val.trim().is_empty() {
                None
            } else {
                Some(s_val.as_str())
            };
            let list = core::filter_search_analytics_insights(&rows, &filters.get(), search_term);
            pagination.update(|p| p.total = list.len() as u64);
            list
        }
    });

    let paged_rows = Memo::new(move |_| {
        let list = filtered_rows.get();
        let p = pagination.get();
        let start = (p.page.saturating_sub(1)) * p.page_size;
        list.into_iter()
            .skip(start)
            .take(p.page_size)
            .collect::<Vec<_>>()
    });

    let on_filters_change = Callback::new(move |new_filters: ColumnFilters| {
        filters.set(new_filters);
    });

    let cell_renderer = Callback::new(
        move |(row, col_id): (core::SearchAnalyticsInsightRowViewModel, String)| {
            match col_id.as_str() {
            "query" => view! { <span class="font-medium text-card-foreground">{row.query}</span> }.into_any(),
            "hits" => view! { <span class="text-xs text-muted-foreground">{row.hits}</span> }.into_any(),
            "zero_result_hits" => view! { <span class="text-xs text-muted-foreground">{row.zero_result_hits}</span> }.into_any(),
            "clicks" => view! { <span class="text-xs text-muted-foreground">{row.clicks}</span> }.into_any(),
            "ctr" => view! { <span class="text-xs text-muted-foreground">{row.click_through_rate}</span> }.into_any(),
            "recommendation" => view! { <span class="inline-flex rounded-full bg-accent/50 px-2.5 py-0.5 text-xs font-medium text-accent-foreground">{row.recommendation}</span> }.into_any(),
            _ => ().into_any(),
        }
        },
    );

    view! {
        <div class="space-y-3">
            <div class="flex flex-col sm:flex-row gap-3">
                <div class="flex-1">
                    <input
                        type="text"
                        placeholder={if is_ru { "Поиск по рекомендациям..." } else { "Search recommendations..." }}
                        class="w-full px-3 py-1.5 border rounded-xl shadow-sm focus:ring-primary focus:border-primary text-sm bg-background border-border text-foreground placeholder:text-muted-foreground"
                        prop:value=move || search.get()
                        on:input=move |ev| search.set(event_target_value(&ev))
                    />
                </div>
            </div>

            <DataGrid
                aria_label=t(locale, "search.analytics.insightsTable", "Search insights")
                columns=columns
                data=Signal::derive(move || paged_rows.get())
                key_fn=|row: &core::SearchAnalyticsInsightRowViewModel| row.query.clone()
                cell_renderer=cell_renderer
                empty_message=empty_message
                selection=selection
                pagination=pagination
                filters=filters
                on_filter_change=on_filters_change
                on_row_click=Callback::new(|_| ())
            />
        </div>
    }
    .into_any()
}

fn preview_result_action(
    query_log_id: Option<String>,
    document_id: String,
    url: Option<String>,
    index: usize,
    labels: core::SearchPreviewLabels,
) -> impl IntoView {
    let Some(url) = url else {
        return view! { <p class="mt-4 text-xs text-muted-foreground">{labels.no_target_url}</p> }
            .into_any();
    };

    let token = rustok_auth_ui::ui::leptos::hooks::use_token();
    let tenant = rustok_auth_ui::ui::leptos::hooks::use_tenant();

    view! {
        <a
            class="mt-4 inline-flex text-sm font-medium text-primary hover:underline"
            href=url.clone()
            on:click=move |ev| {
                let Some(query_log_id) = query_log_id.clone() else {
                    return;
                };
                let Some(window) = web_sys::window() else {
                    return;
                };
                ev.prevent_default();
                let token_value = token.get_untracked();
                let tenant_value = tenant.get_untracked();
                let document_id = document_id.clone();
                let url = url.clone();
                spawn_local(async move {
                    if let Err(err) = transport::track_search_click(
                        token_value,
                        tenant_value,
                        query_log_id,
                        document_id,
                        Some((index + 1) as i32),
                        Some(url.clone()),
                    )
                    .await
                    {
                        tracing::warn!(error = ?err, "Failed to track search click");
                    }
                    if let Err(err) = window.location().set_href(&url) {
                        tracing::warn!(error = ?err, url = %url, "Failed to set window href");
                    }
                });
            }
        >
            {labels.open_result}
        </a>
    }
    .into_any()
}

fn lagging_table(
    rows: Vec<LaggingSearchDocumentPayload>,
    ui_locale: Option<String>,
) -> impl IntoView {
    let locale = ui_locale.as_deref();
    let is_ru = locale.map(|l| l.starts_with("ru")).unwrap_or(false);
    let all_rows = core::build_lagging_search_document_row_view_models(rows);
    let empty_message = t(
        locale,
        "search.analytics.lagging.empty",
        "No lagging documents detected. Search projection is currently caught up.",
    )
    .to_string();
    if all_rows.is_empty() {
        return view! { <div class="rounded-xl border border-dashed border-border p-12 text-center"><p class="text-sm text-muted-foreground">{empty_message}</p></div> }.into_any();
    }

    let columns = core::lagging_search_document_grid_columns(locale);
    let search = RwSignal::new(String::new());
    let filters = RwSignal::new(ColumnFilters::new());
    let selection = RwSignal::new(RowSelection::new());
    let pagination = RwSignal::new(GridPagination::new(1, 10, all_rows.len() as u64));

    let rows_clone = all_rows.clone();
    let filtered_rows = Memo::new({
        let rows = rows_clone.clone();
        move |_| {
            let s_val = search.get();
            let search_term = if s_val.trim().is_empty() {
                None
            } else {
                Some(s_val.as_str())
            };
            let list = core::filter_lagging_search_documents(&rows, &filters.get(), search_term);
            pagination.update(|p| p.total = list.len() as u64);
            list
        }
    });

    let paged_rows = Memo::new(move |_| {
        let list = filtered_rows.get();
        let p = pagination.get();
        let start = (p.page.saturating_sub(1)) * p.page_size;
        list.into_iter()
            .skip(start)
            .take(p.page_size)
            .collect::<Vec<_>>()
    });

    let on_filters_change = Callback::new(move |new_filters: ColumnFilters| {
        filters.set(new_filters);
    });

    let cell_renderer = Callback::new(
        move |(row, col_id): (core::LaggingSearchDocumentRowViewModel, String)| {
            match col_id.as_str() {
            "title" => view! {
                <div>
                    <div class="font-medium text-card-foreground">{row.title}</div>
                    <div class="mt-0.5 text-xs text-muted-foreground">{row.document_key}</div>
                </div>
            }.into_any(),
            "source" => view! { <span class="text-xs text-muted-foreground">{row.source_status_label}</span> }.into_any(),
            "locale" => view! { <span class="text-xs font-mono text-muted-foreground">{row.locale}</span> }.into_any(),
            "lag" => view! { <span class="inline-flex rounded-full border border-amber-200 bg-amber-50 px-2.5 py-0.5 text-xs font-semibold text-amber-700">{row.lag}</span> }.into_any(),
            "indexed_at" => view! { <span class="text-xs text-muted-foreground">{row.indexed_at}</span> }.into_any(),
            "updated_at" => view! { <span class="text-xs text-muted-foreground">{row.updated_at}</span> }.into_any(),
            _ => ().into_any(),
        }
        },
    );

    view! {
        <div class="space-y-3">
            <div class="flex flex-col sm:flex-row gap-3">
                <div class="flex-1">
                    <input
                        type="text"
                        placeholder={if is_ru { "Поиск по документам и источникам..." } else { "Search documents and sources..." }}
                        class="w-full px-3 py-1.5 border rounded-xl shadow-sm focus:ring-primary focus:border-primary text-sm bg-background border-border text-foreground placeholder:text-muted-foreground"
                        prop:value=move || search.get()
                        on:input=move |ev| search.set(event_target_value(&ev))
                    />
                </div>
            </div>

            <DataGrid
                aria_label=t(locale, "search.analytics.laggingTable", "Lagging documents")
                columns=columns
                data=Signal::derive(move || paged_rows.get())
                key_fn=|row: &core::LaggingSearchDocumentRowViewModel| row.document_key.clone()
                cell_renderer=cell_renderer
                empty_message=empty_message
                selection=selection
                pagination=pagination
                filters=filters
                on_filter_change=on_filters_change
                on_row_click=Callback::new(|_| ())
            />
        </div>
    }
    .into_any()
}

fn consistency_table(
    rows: Vec<SearchConsistencyIssuePayload>,
    ui_locale: Option<String>,
) -> impl IntoView {
    let locale = ui_locale.as_deref();
    let is_ru = locale.map(|l| l.starts_with("ru")).unwrap_or(false);
    let labels = core::SearchConsistencyIssueLabels {
        missing: t(locale, "search.issue.missing", "missing"),
        orphaned: t(locale, "search.issue.orphaned", "orphaned"),
        not_indexed: t(locale, "search.common.notIndexed", "not indexed"),
    };
    let all_rows = core::build_search_consistency_issue_row_view_models(rows, &labels);
    let empty_message = t(
        locale,
        "search.analytics.consistency.empty",
        "No missing or orphaned search documents detected. Projection consistency is healthy.",
    )
    .to_string();
    if all_rows.is_empty() {
        return view! { <div class="rounded-xl border border-dashed border-border p-12 text-center"><p class="text-sm text-muted-foreground">{empty_message}</p></div> }.into_any();
    }

    let columns = core::search_consistency_issue_grid_columns(locale);
    let search = RwSignal::new(String::new());
    let filters = RwSignal::new(ColumnFilters::new());
    let selection = RwSignal::new(RowSelection::new());
    let pagination = RwSignal::new(GridPagination::new(1, 10, all_rows.len() as u64));

    let rows_clone = all_rows.clone();
    let filtered_rows = Memo::new({
        let rows = rows_clone.clone();
        move |_| {
            let s_val = search.get();
            let search_term = if s_val.trim().is_empty() {
                None
            } else {
                Some(s_val.as_str())
            };
            let list = core::filter_search_consistency_issues(&rows, &filters.get(), search_term);
            pagination.update(|p| p.total = list.len() as u64);
            list
        }
    });

    let paged_rows = Memo::new(move |_| {
        let list = filtered_rows.get();
        let p = pagination.get();
        let start = (p.page.saturating_sub(1)) * p.page_size;
        list.into_iter()
            .skip(start)
            .take(p.page_size)
            .collect::<Vec<_>>()
    });

    let on_filters_change = Callback::new(move |new_filters: ColumnFilters| {
        filters.set(new_filters);
    });

    let cell_renderer = Callback::new(
        move |(row, col_id): (core::SearchConsistencyIssueRowViewModel, String)| {
            match col_id.as_str() {
            "issue" => view! {
                <span class=format!("inline-flex rounded-full border px-2.5 py-0.5 text-xs font-semibold {}", row.issue_badge_class)>
                    {row.issue_label}
                </span>
            }.into_any(),
            "title" => view! {
                <div>
                    <div class="font-medium text-card-foreground">{row.title}</div>
                    <div class="mt-0.5 text-xs text-muted-foreground">{row.document_key}</div>
                </div>
            }.into_any(),
            "source" => view! { <span class="text-xs text-muted-foreground">{row.source_status_label}</span> }.into_any(),
            "locale" => view! { <span class="text-xs font-mono text-muted-foreground">{row.locale}</span> }.into_any(),
            "updated_at" => view! { <span class="text-xs text-muted-foreground">{row.updated_at}</span> }.into_any(),
            "indexed_at" => view! { <span class="text-xs text-muted-foreground">{row.indexed_at}</span> }.into_any(),
            _ => ().into_any(),
        }
        },
    );

    view! {
        <div class="space-y-3">
            <div class="flex flex-col sm:flex-row gap-3">
                <div class="flex-1">
                    <input
                        type="text"
                        placeholder={if is_ru { "Поиск по проблемам консистентности..." } else { "Search consistency issues..." }}
                        class="w-full px-3 py-1.5 border rounded-xl shadow-sm focus:ring-primary focus:border-primary text-sm bg-background border-border text-foreground placeholder:text-muted-foreground"
                        prop:value=move || search.get()
                        on:input=move |ev| search.set(event_target_value(&ev))
                    />
                </div>
            </div>

            <DataGrid
                aria_label=t(locale, "search.analytics.consistencyTable", "Consistency issues")
                columns=columns
                data=Signal::derive(move || paged_rows.get())
                key_fn=|row: &core::SearchConsistencyIssueRowViewModel| row.document_key.clone()
                cell_renderer=cell_renderer
                empty_message=empty_message
                selection=selection
                pagination=pagination
                filters=filters
                on_filter_change=on_filters_change
                on_row_click=Callback::new(|_| ())
            />
        </div>
    }
    .into_any()
}

#[component]
fn DictionariesView() -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let ui_locale = route_context.locale.clone();
    let locale = ui_locale.as_deref();
    let token = rustok_auth_ui::ui::leptos::hooks::use_token();
    let tenant = rustok_auth_ui::ui::leptos::hooks::use_tenant();
    let (refresh_nonce, set_refresh_nonce) = signal(0_u64);
    let (feedback, set_feedback) = signal(Option::<String>::None);
    let (busy, set_busy) = signal(false);
    let (synonym_term, set_synonym_term) = signal(String::new());
    let (synonym_values, set_synonym_values) = signal(String::new());
    let (stop_word_value, set_stop_word_value) = signal(String::new());
    let (pin_query_text, set_pin_query_text) = signal(String::new());
    let (pin_document_id, set_pin_document_id) = signal(String::new());
    let (pin_position, set_pin_position) = signal("1".to_string());
    let saving_label = t(locale, "search.action.saving", "Saving...");
    let saving_label_for_synonyms = saving_label.clone();
    let saving_label_for_stop_words = saving_label.clone();
    let saving_label_for_pin_rules = saving_label.clone();
    let save_synonym_group_label = t(
        locale,
        "search.dictionary.action.saveSynonymGroup",
        "Save Synonym Group",
    );
    let add_stop_word_label = t(
        locale,
        "search.dictionary.action.addStopWord",
        "Add Stop Word",
    );
    let save_pin_rule_label = t(
        locale,
        "search.dictionary.action.savePinRule",
        "Save Pin Rule",
    );
    let synonym_updated_label = t(
        locale,
        "search.dictionary.feedback.synonymUpdated",
        "Synonym dictionary updated.",
    );
    let synonym_save_error_label = t(
        locale,
        "search.dictionary.error.saveSynonym",
        "Failed to save synonym",
    );
    let stop_word_updated_label = t(
        locale,
        "search.dictionary.feedback.stopWordUpdated",
        "Stop-word dictionary updated.",
    );
    let stop_word_save_error_label = t(
        locale,
        "search.dictionary.error.addStopWord",
        "Failed to add stop word",
    );
    let pin_position_error_label = t(
        locale,
        "search.dictionary.error.invalidPinnedPosition",
        "Pinned position must be a positive integer.",
    );
    let pin_rule_updated_label = t(
        locale,
        "search.dictionary.feedback.pinRuleUpdated",
        "Pinned result rule updated.",
    );
    let pin_rule_save_error_label = t(
        locale,
        "search.dictionary.error.savePinRule",
        "Failed to save pinned result rule",
    );
    let synonym_removed_label = t(
        locale,
        "search.dictionary.feedback.synonymRemoved",
        "Synonym removed.",
    );
    let synonym_remove_error_label = t(
        locale,
        "search.dictionary.error.removeSynonym",
        "Failed to remove synonym",
    );
    let stop_word_removed_label = t(
        locale,
        "search.dictionary.feedback.stopWordRemoved",
        "Stop word removed.",
    );
    let stop_word_remove_error_label = t(
        locale,
        "search.dictionary.error.removeStopWord",
        "Failed to remove stop word",
    );
    let pin_rule_removed_label = t(
        locale,
        "search.dictionary.feedback.pinRuleRemoved",
        "Pinned rule removed.",
    );
    let pin_rule_remove_error_label = t(
        locale,
        "search.dictionary.error.removePinRule",
        "Failed to remove pinned rule",
    );
    let load_dictionaries_error_label = t(
        locale,
        "search.error.loadDictionaries",
        "Failed to load search dictionaries",
    );

    let snapshot = loaded_resource(
        move || (token.get(), tenant.get(), refresh_nonce.get()),
        move |(token_value, tenant_value, _)| async move {
            transport::fetch_dictionary_snapshot(token_value, tenant_value).await
        },
    );

    let submit_synonym = Callback::new(move |ev: SubmitEvent| {
        ev.prevent_default();
        set_busy.set(true);
        set_feedback.set(None);
        spawn_local({
            let token_value = token.get_untracked();
            let tenant_value = tenant.get_untracked();
            let term = synonym_term.get_untracked();
            let synonyms = synonym_values.get_untracked();
            let request =
                core::build_search_synonym_mutation_request(core::SearchSynonymMutationInput {
                    term: term.as_str(),
                    synonyms: synonyms.as_str(),
                });
            let synonym_updated_label = synonym_updated_label.clone();
            let synonym_save_error_label = synonym_save_error_label.clone();
            async move {
                match transport::upsert_search_synonym(
                    token_value,
                    tenant_value,
                    request.term,
                    request.synonyms,
                )
                .await
                {
                    Ok(_) => {
                        set_feedback.set(Some(synonym_updated_label));
                        set_synonym_term.set(String::new());
                        set_synonym_values.set(String::new());
                        set_refresh_nonce.update(|value| *value += 1);
                    }
                    Err(err) => {
                        set_feedback.set(Some(core::error_with_context(
                            synonym_save_error_label.as_str(),
                            &err.to_string(),
                        )));
                    }
                }
                set_busy.set(false);
            }
        });
    });

    let submit_stop_word = Callback::new(move |ev: SubmitEvent| {
        ev.prevent_default();
        set_busy.set(true);
        set_feedback.set(None);
        spawn_local({
            let token_value = token.get_untracked();
            let tenant_value = tenant.get_untracked();
            let value = stop_word_value.get_untracked();
            let request =
                core::build_search_stop_word_mutation_request(core::SearchStopWordMutationInput {
                    value: value.as_str(),
                });
            let stop_word_updated_label = stop_word_updated_label.clone();
            let stop_word_save_error_label = stop_word_save_error_label.clone();
            async move {
                match transport::add_search_stop_word(token_value, tenant_value, request.value)
                    .await
                {
                    Ok(_) => {
                        set_feedback.set(Some(stop_word_updated_label));
                        set_stop_word_value.set(String::new());
                        set_refresh_nonce.update(|nonce| *nonce += 1);
                    }
                    Err(err) => {
                        set_feedback.set(Some(core::error_with_context(
                            stop_word_save_error_label.as_str(),
                            &err.to_string(),
                        )));
                    }
                }
                set_busy.set(false);
            }
        });
    });

    let submit_pin_rule = Callback::new(move |ev: SubmitEvent| {
        ev.prevent_default();
        let query_text = pin_query_text.get_untracked();
        let document_id = pin_document_id.get_untracked();
        let pinned_position = pin_position.get_untracked();
        let request = match core::build_search_pin_rule_mutation_request(
            core::SearchPinRuleMutationInput {
                query_text: query_text.as_str(),
                document_id: document_id.as_str(),
                pinned_position: pinned_position.as_str(),
            },
            pin_position_error_label.as_str(),
        ) {
            Ok(request) => request,
            Err(err) => {
                set_feedback.set(Some(err));
                return;
            }
        };

        set_busy.set(true);
        set_feedback.set(None);
        spawn_local({
            let token_value = token.get_untracked();
            let tenant_value = tenant.get_untracked();
            let pin_rule_updated_label = pin_rule_updated_label.clone();
            let pin_rule_save_error_label = pin_rule_save_error_label.clone();
            async move {
                match transport::upsert_search_pin_rule(
                    token_value,
                    tenant_value,
                    request.query_text,
                    request.document_id,
                    request.pinned_position,
                )
                .await
                {
                    Ok(_) => {
                        set_feedback.set(Some(pin_rule_updated_label));
                        set_pin_query_text.set(String::new());
                        set_pin_document_id.set(String::new());
                        set_pin_position.set("1".to_string());
                        set_refresh_nonce.update(|nonce| *nonce += 1);
                    }
                    Err(err) => {
                        set_feedback.set(Some(core::error_with_context(
                            pin_rule_save_error_label.as_str(),
                            &err.to_string(),
                        )));
                    }
                }
                set_busy.set(false);
            }
        });
    });

    let delete_synonym = Callback::new(move |synonym_id: String| {
        set_busy.set(true);
        set_feedback.set(None);
        spawn_local({
            let token_value = token.get_untracked();
            let tenant_value = tenant.get_untracked();
            let synonym_removed_label = synonym_removed_label.clone();
            let synonym_remove_error_label = synonym_remove_error_label.clone();
            async move {
                match transport::delete_search_synonym(token_value, tenant_value, synonym_id).await
                {
                    Ok(_) => {
                        set_feedback.set(Some(synonym_removed_label));
                        set_refresh_nonce.update(|nonce| *nonce += 1);
                    }
                    Err(err) => {
                        set_feedback.set(Some(core::error_with_context(
                            synonym_remove_error_label.as_str(),
                            &err.to_string(),
                        )));
                    }
                }
                set_busy.set(false);
            }
        });
    });

    let delete_stop_word = Callback::new(move |stop_word_id: String| {
        set_busy.set(true);
        set_feedback.set(None);
        spawn_local({
            let token_value = token.get_untracked();
            let tenant_value = tenant.get_untracked();
            let stop_word_removed_label = stop_word_removed_label.clone();
            let stop_word_remove_error_label = stop_word_remove_error_label.clone();
            async move {
                match transport::delete_search_stop_word(token_value, tenant_value, stop_word_id)
                    .await
                {
                    Ok(_) => {
                        set_feedback.set(Some(stop_word_removed_label));
                        set_refresh_nonce.update(|nonce| *nonce += 1);
                    }
                    Err(err) => {
                        set_feedback.set(Some(core::error_with_context(
                            stop_word_remove_error_label.as_str(),
                            &err.to_string(),
                        )));
                    }
                }
                set_busy.set(false);
            }
        });
    });

    let delete_query_rule = Callback::new(move |query_rule_id: String| {
        set_busy.set(true);
        set_feedback.set(None);
        spawn_local({
            let token_value = token.get_untracked();
            let tenant_value = tenant.get_untracked();
            let pin_rule_removed_label = pin_rule_removed_label.clone();
            let pin_rule_remove_error_label = pin_rule_remove_error_label.clone();
            async move {
                match transport::delete_search_query_rule(token_value, tenant_value, query_rule_id)
                    .await
                {
                    Ok(_) => {
                        set_feedback.set(Some(pin_rule_removed_label));
                        set_refresh_nonce.update(|nonce| *nonce += 1);
                    }
                    Err(err) => {
                        set_feedback.set(Some(core::error_with_context(
                            pin_rule_remove_error_label.as_str(),
                            &err.to_string(),
                        )));
                    }
                }
                set_busy.set(false);
            }
        });
    });

    view! {
        <section class="space-y-6">
            <div class="rounded-2xl border border-border bg-card p-6 shadow-sm">
                <div class="space-y-1">
                    <h2 class="text-lg font-semibold text-card-foreground">{t(locale, "search.dictionary.title", "Search Dictionaries")}</h2>
                    <p class="text-sm text-muted-foreground">
                        {t(locale, "search.dictionary.subtitle", "Tenant-owned stop words, synonyms, and exact-query pin rules. These dictionaries apply to both admin preview and storefront search on the shared backend contract.")}
                    </p>
                </div>
                <Show when=move || feedback.get().is_some()>
                    <div class="mt-4 rounded-xl border border-border bg-muted/20 px-4 py-3 text-sm text-muted-foreground">
                        {move || feedback.get().unwrap_or_default()}
                    </div>
                </Show>
            </div>

            <div class="grid gap-6 xl:grid-cols-3">
                <form class="space-y-4 rounded-2xl border border-border bg-card p-6 shadow-sm" on:submit=move |ev| submit_synonym.run(ev)>
                    <div class="space-y-1">
                        <h3 class="text-base font-semibold text-card-foreground">{t(locale, "search.dictionary.synonyms.title", "Synonyms")}</h3>
                        <p class="text-sm text-muted-foreground">{t(locale, "search.dictionary.synonyms.subtitle", "Expand exact tokens into equivalent search terms.")}</p>
                    </div>
                    <label class="block space-y-2">
                        <span class="text-sm font-medium text-card-foreground">{t(locale, "search.dictionary.synonyms.term", "Canonical term")}</span>
                        <input type="text" class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=synonym_term on:input=move |ev| set_synonym_term.set(event_target_value(&ev)) />
                    </label>
                    <label class="block space-y-2">
                        <span class="text-sm font-medium text-card-foreground">{t(locale, "search.dictionary.synonyms.values", "Synonyms (CSV)")}</span>
                        <input type="text" class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=synonym_values on:input=move |ev| set_synonym_values.set(event_target_value(&ev)) />
                    </label>
                    <button type="submit" class="inline-flex w-full items-center justify-center rounded-lg bg-primary px-4 py-2 text-sm font-medium text-primary-foreground transition hover:bg-primary/90 disabled:opacity-50" disabled=move || busy.get()>
                        {move || if busy.get() { saving_label_for_synonyms.clone() } else { save_synonym_group_label.clone() }}
                    </button>
                </form>

                <form class="space-y-4 rounded-2xl border border-border bg-card p-6 shadow-sm" on:submit=move |ev| submit_stop_word.run(ev)>
                    <div class="space-y-1">
                        <h3 class="text-base font-semibold text-card-foreground">{t(locale, "search.dictionary.stopWords.title", "Stop Words")}</h3>
                        <p class="text-sm text-muted-foreground">{t(locale, "search.dictionary.stopWords.subtitle", "Remove low-signal tokens before FTS execution.")}</p>
                    </div>
                    <label class="block space-y-2">
                        <span class="text-sm font-medium text-card-foreground">{t(locale, "search.dictionary.stopWords.value", "Stop word")}</span>
                        <input type="text" class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=stop_word_value on:input=move |ev| set_stop_word_value.set(event_target_value(&ev)) />
                    </label>
                    <button type="submit" class="inline-flex w-full items-center justify-center rounded-lg bg-primary px-4 py-2 text-sm font-medium text-primary-foreground transition hover:bg-primary/90 disabled:opacity-50" disabled=move || busy.get()>
                        {move || if busy.get() { saving_label_for_stop_words.clone() } else { add_stop_word_label.clone() }}
                    </button>
                </form>

                <form class="space-y-4 rounded-2xl border border-border bg-card p-6 shadow-sm" on:submit=move |ev| submit_pin_rule.run(ev)>
                    <div class="space-y-1">
                        <h3 class="text-base font-semibold text-card-foreground">{t(locale, "search.dictionary.pinRules.title", "Pinned Results")}</h3>
                        <p class="text-sm text-muted-foreground">{t(locale, "search.dictionary.pinRules.subtitle", "Pin an existing search document for an exact normalized query.")}</p>
                    </div>
                    <label class="block space-y-2">
                        <span class="text-sm font-medium text-card-foreground">{t(locale, "search.dictionary.pinRules.queryText", "Query text")}</span>
                        <input type="text" class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=pin_query_text on:input=move |ev| set_pin_query_text.set(event_target_value(&ev)) />
                    </label>
                    <label class="block space-y-2">
                        <span class="text-sm font-medium text-card-foreground">{t(locale, "search.dictionary.pinRules.documentId", "Document ID")}</span>
                        <input type="text" class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=pin_document_id on:input=move |ev| set_pin_document_id.set(event_target_value(&ev)) />
                    </label>
                    <label class="block space-y-2">
                        <span class="text-sm font-medium text-card-foreground">{t(locale, "search.dictionary.pinRules.position", "Pinned position")}</span>
                        <input type="number" min="1" class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm" prop:value=pin_position on:input=move |ev| set_pin_position.set(event_target_value(&ev)) />
                    </label>
                    <button type="submit" class="inline-flex w-full items-center justify-center rounded-lg bg-primary px-4 py-2 text-sm font-medium text-primary-foreground transition hover:bg-primary/90 disabled:opacity-50" disabled=move || busy.get()>
                        {move || if busy.get() { saving_label_for_pin_rules.clone() } else { save_pin_rule_label.clone() }}
                    </button>
                </form>
            </div>

            <Suspense fallback=move || view! { <div class="h-32 animate-pulse rounded-2xl bg-muted"></div> }>
                {move || snapshot.get().map(|result| match result {
                    Ok(snapshot) => dictionaries_tables(snapshot, busy, delete_synonym, delete_stop_word, delete_query_rule, ui_locale.clone()).into_any(),
                    Err(err) => view! {
                        <div class="rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">
                            {core::error_with_context(load_dictionaries_error_label.as_str(), &err.to_string())}
                        </div>
                    }.into_any(),
                })}
            </Suspense>
        </section>
    }
}

fn dictionaries_tables(
    snapshot: SearchDictionarySnapshotPayload,
    busy: ReadSignal<bool>,
    delete_synonym: Callback<String>,
    delete_stop_word: Callback<String>,
    delete_query_rule: Callback<String>,
    ui_locale: Option<String>,
) -> impl IntoView {
    let locale = ui_locale.as_deref();
    view! {
        <div class="space-y-6">
            <section class="rounded-2xl border border-border bg-card p-6 shadow-sm">
                <div class="space-y-1">
                    <h3 class="text-base font-semibold text-card-foreground">{t(locale, "search.dictionary.synonymGroups.title", "Synonym Groups")}</h3>
                    <p class="text-sm text-muted-foreground">{t(locale, "search.dictionary.synonymGroups.subtitle", "Each group expands all included terms as equivalent tokens.")}</p>
                </div>
                <div class="mt-5">{synonyms_table(core::build_search_synonym_row_view_models(snapshot.synonyms), busy, delete_synonym, ui_locale.clone())}</div>
            </section>
            <section class="rounded-2xl border border-border bg-card p-6 shadow-sm">
                <div class="space-y-1">
                    <h3 class="text-base font-semibold text-card-foreground">{t(locale, "search.dictionary.stopWords.title", "Stop Words")}</h3>
                    <p class="text-sm text-muted-foreground">{t(locale, "search.dictionary.stopWords.tableSubtitle", "Terms removed from the effective FTS query.")}</p>
                </div>
                <div class="mt-5">{stop_words_table(core::build_search_stop_word_row_view_models(snapshot.stop_words), busy, delete_stop_word, ui_locale.clone())}</div>
            </section>
            <section class="rounded-2xl border border-border bg-card p-6 shadow-sm">
                <div class="space-y-1">
                    <h3 class="text-base font-semibold text-card-foreground">{t(locale, "search.dictionary.pinRules.tableTitle", "Pinned Query Rules")}</h3>
                    <p class="text-sm text-muted-foreground">{t(locale, "search.dictionary.pinRules.tableSubtitle", "Exact normalized queries that promote specific documents to chosen positions.")}</p>
                </div>
                <div class="mt-5">{query_rules_table(core::build_search_query_rule_row_view_models(snapshot.query_rules), busy, delete_query_rule, ui_locale.clone())}</div>
            </section>
        </div>
    }
}

fn synonyms_table(
    rows: Vec<core::SearchSynonymRowViewModel>,
    busy: ReadSignal<bool>,
    delete_synonym: Callback<String>,
    ui_locale: Option<String>,
) -> impl IntoView {
    let locale = ui_locale.as_deref();
    let is_ru = locale.map(|l| l.starts_with("ru")).unwrap_or(false);
    let empty_message = t(
        locale,
        "search.dictionary.synonymGroups.empty",
        "No synonym groups configured yet.",
    )
    .to_string();
    if rows.is_empty() {
        return view! { <div class="rounded-xl border border-dashed border-border p-8 text-center text-sm text-muted-foreground">{empty_message}</div> }.into_any();
    }

    let columns = core::search_synonym_grid_columns(locale);
    let search = RwSignal::new(String::new());
    let filters = RwSignal::new(ColumnFilters::new());
    let selection = RwSignal::new(RowSelection::new());
    let pagination = RwSignal::new(GridPagination::new(1, 10, rows.len() as u64));

    let rows_clone = rows.clone();
    let filtered_rows = Memo::new({
        let rows = rows_clone.clone();
        move |_| {
            let s_val = search.get();
            let search_term = if s_val.trim().is_empty() {
                None
            } else {
                Some(s_val.as_str())
            };
            let list = core::filter_search_synonyms(&rows, &filters.get(), search_term);
            pagination.update(|p| p.total = list.len() as u64);
            list
        }
    });

    let paged_rows = Memo::new(move |_| {
        let list = filtered_rows.get();
        let p = pagination.get();
        let start = (p.page.saturating_sub(1)) * p.page_size;
        list.into_iter()
            .skip(start)
            .take(p.page_size)
            .collect::<Vec<_>>()
    });

    let on_filters_change = Callback::new(move |new_filters: ColumnFilters| {
        filters.set(new_filters);
    });

    let cell_locale = ui_locale.clone();
    let cell_delete = delete_synonym;

    let cell_renderer = Callback::new(
        move |(row, col_id): (core::SearchSynonymRowViewModel, String)| match col_id.as_str() {
            "term" => view! { <span class="font-medium text-card-foreground">{row.term}</span> }
                .into_any(),
            "synonyms" => {
                view! { <span class="text-xs text-muted-foreground">{row.synonyms_summary}</span> }
                    .into_any()
            }
            "updated_at" => {
                view! { <span class="text-xs text-muted-foreground">{row.updated_at}</span> }
                    .into_any()
            }
            "actions" => {
                let syn_id = row.id.clone();
                let on_del = cell_delete;
                let btn_locale = cell_locale.clone();
                view! {
                    <button
                        type="button"
                        class="inline-flex rounded-lg border border-border px-3 py-1 text-xs font-medium text-foreground transition hover:bg-accent disabled:opacity-50"
                        disabled=move || busy.get()
                        on:click=move |_| on_del.run(syn_id.clone())
                    >
                        {t(btn_locale.as_deref(), "search.action.delete", "Delete")}
                    </button>
                }.into_any()
            }
            _ => ().into_any(),
        },
    );

    let rows_for_batch = rows.clone();
    let batch_delete = {
        let on_del = delete_synonym;
        let rows_map = rows_for_batch.clone();
        Callback::new(move |_: MouseEvent| {
            let sel = selection.get();
            for item in &rows_map {
                if sel.is_selected(&item.id) {
                    on_del.run(item.id.clone());
                }
            }
            selection.update(|s| s.clear());
        })
    };

    view! {
        <div class="space-y-3">
            <div class="flex flex-col sm:flex-row gap-3">
                <div class="flex-1">
                    <input
                        type="text"
                        placeholder={if is_ru { "Поиск по синонимам..." } else { "Search synonyms..." }}
                        class="w-full px-3 py-1.5 border rounded-xl shadow-sm focus:ring-primary focus:border-primary text-sm bg-background border-border text-foreground placeholder:text-muted-foreground"
                        prop:value=move || search.get()
                        on:input=move |ev| search.set(event_target_value(&ev))
                    />
                </div>
            </div>

            <Show when=move || !selection.get().is_empty()>
                <div class="flex items-center justify-between gap-3 px-4 py-2.5 rounded-xl border border-destructive/20 bg-destructive/5 text-sm">
                    <span class="font-medium text-foreground">
                        {move || format!("{} {} {}", selection.get().count(), if is_ru { "выбрано" } else { "selected" }, if is_ru { "синонимов" } else { "synonyms" })}
                    </span>
                    <div class="flex items-center gap-2">
                        <button
                            type="button"
                            disabled=move || busy.get()
                            class="inline-flex items-center gap-1.5 rounded-lg border border-destructive/20 bg-destructive/10 px-3 py-1 text-xs font-semibold text-destructive hover:bg-destructive/20 disabled:opacity-50 transition-colors"
                            on:click=move |ev| batch_delete.run(ev)
                        >
                            {if is_ru { "Удалить выбранные" } else { "Delete Selected" }}
                        </button>
                        <button
                            type="button"
                            class="h-6 px-2.5 rounded-lg text-xs text-muted-foreground hover:text-foreground transition border border-border bg-background"
                            on:click=move |_| selection.update(|s| s.clear())
                        >
                            {if is_ru { "Снять выбор" } else { "Clear" }}
                        </button>
                    </div>
                </div>
            </Show>

            <DataGrid
                aria_label=t(locale, "search.synonyms.table", "Synonyms")
                columns=columns
                data=Signal::derive(move || paged_rows.get())
                key_fn=|row: &core::SearchSynonymRowViewModel| row.id.clone()
                cell_renderer=cell_renderer
                empty_message=empty_message
                selection=selection
                pagination=pagination
                filters=filters
                on_filter_change=on_filters_change
                on_row_click=Callback::new(|_| ())
            />
        </div>
    }
    .into_any()
}

fn stop_words_table(
    rows: Vec<core::SearchStopWordRowViewModel>,
    busy: ReadSignal<bool>,
    delete_stop_word: Callback<String>,
    ui_locale: Option<String>,
) -> impl IntoView {
    let locale = ui_locale.as_deref();
    let is_ru = locale.map(|l| l.starts_with("ru")).unwrap_or(false);
    let empty_message = t(
        locale,
        "search.dictionary.stopWords.empty",
        "No stop words configured yet.",
    )
    .to_string();
    if rows.is_empty() {
        return view! { <div class="rounded-xl border border-dashed border-border p-8 text-center text-sm text-muted-foreground">{empty_message}</div> }.into_any();
    }

    let columns = core::search_stop_word_grid_columns(locale);
    let search = RwSignal::new(String::new());
    let filters = RwSignal::new(ColumnFilters::new());
    let selection = RwSignal::new(RowSelection::new());
    let pagination = RwSignal::new(GridPagination::new(1, 10, rows.len() as u64));

    let rows_clone = rows.clone();
    let filtered_rows = Memo::new({
        let rows = rows_clone.clone();
        move |_| {
            let s_val = search.get();
            let search_term = if s_val.trim().is_empty() {
                None
            } else {
                Some(s_val.as_str())
            };
            let list = core::filter_search_stop_words(&rows, &filters.get(), search_term);
            pagination.update(|p| p.total = list.len() as u64);
            list
        }
    });

    let paged_rows = Memo::new(move |_| {
        let list = filtered_rows.get();
        let p = pagination.get();
        let start = (p.page.saturating_sub(1)) * p.page_size;
        list.into_iter()
            .skip(start)
            .take(p.page_size)
            .collect::<Vec<_>>()
    });

    let on_filters_change = Callback::new(move |new_filters: ColumnFilters| {
        filters.set(new_filters);
    });

    let cell_locale = ui_locale.clone();
    let cell_delete = delete_stop_word;

    let cell_renderer = Callback::new(
        move |(row, col_id): (core::SearchStopWordRowViewModel, String)| match col_id.as_str() {
            "value" => view! { <span class="font-medium text-card-foreground">{row.value}</span> }
                .into_any(),
            "updated_at" => {
                view! { <span class="text-xs text-muted-foreground">{row.updated_at}</span> }
                    .into_any()
            }
            "actions" => {
                let stop_id = row.id.clone();
                let on_del = cell_delete;
                let btn_locale = cell_locale.clone();
                view! {
                    <button
                        type="button"
                        class="inline-flex rounded-lg border border-border px-3 py-1 text-xs font-medium text-foreground transition hover:bg-accent disabled:opacity-50"
                        disabled=move || busy.get()
                        on:click=move |_| on_del.run(stop_id.clone())
                    >
                        {t(btn_locale.as_deref(), "search.action.delete", "Delete")}
                    </button>
                }.into_any()
            }
            _ => ().into_any(),
        },
    );

    let rows_for_batch = rows.clone();
    let batch_delete = {
        let on_del = delete_stop_word;
        let rows_map = rows_for_batch.clone();
        Callback::new(move |_: MouseEvent| {
            let sel = selection.get();
            for item in &rows_map {
                if sel.is_selected(&item.id) {
                    on_del.run(item.id.clone());
                }
            }
            selection.update(|s| s.clear());
        })
    };

    view! {
        <div class="space-y-3">
            <div class="flex flex-col sm:flex-row gap-3">
                <div class="flex-1">
                    <input
                        type="text"
                        placeholder={if is_ru { "Поиск по стоп-словам..." } else { "Search stop words..." }}
                        class="w-full px-3 py-1.5 border rounded-xl shadow-sm focus:ring-primary focus:border-primary text-sm bg-background border-border text-foreground placeholder:text-muted-foreground"
                        prop:value=move || search.get()
                        on:input=move |ev| search.set(event_target_value(&ev))
                    />
                </div>
            </div>

            <Show when=move || !selection.get().is_empty()>
                <div class="flex items-center justify-between gap-3 px-4 py-2.5 rounded-xl border border-destructive/20 bg-destructive/5 text-sm">
                    <span class="font-medium text-foreground">
                        {move || format!("{} {} {}", selection.get().count(), if is_ru { "выбрано" } else { "selected" }, if is_ru { "слов" } else { "words" })}
                    </span>
                    <div class="flex items-center gap-2">
                        <button
                            type="button"
                            disabled=move || busy.get()
                            class="inline-flex items-center gap-1.5 rounded-lg border border-destructive/20 bg-destructive/10 px-3 py-1 text-xs font-semibold text-destructive hover:bg-destructive/20 disabled:opacity-50 transition-colors"
                            on:click=move |ev| batch_delete.run(ev)
                        >
                            {if is_ru { "Удалить выбранные" } else { "Delete Selected" }}
                        </button>
                        <button
                            type="button"
                            class="h-6 px-2.5 rounded-lg text-xs text-muted-foreground hover:text-foreground transition border border-border bg-background"
                            on:click=move |_| selection.update(|s| s.clear())
                        >
                            {if is_ru { "Снять выбор" } else { "Clear" }}
                        </button>
                    </div>
                </div>
            </Show>

            <DataGrid
                aria_label=t(locale, "search.stopWords.table", "Stop words")
                columns=columns
                data=Signal::derive(move || paged_rows.get())
                key_fn=|row: &core::SearchStopWordRowViewModel| row.id.clone()
                cell_renderer=cell_renderer
                empty_message=empty_message
                selection=selection
                pagination=pagination
                filters=filters
                on_filter_change=on_filters_change
                on_row_click=Callback::new(|_| ())
            />
        </div>
    }
    .into_any()
}

fn query_rules_table(
    rows: Vec<core::SearchQueryRuleRowViewModel>,
    busy: ReadSignal<bool>,
    delete_query_rule: Callback<String>,
    ui_locale: Option<String>,
) -> impl IntoView {
    let locale = ui_locale.as_deref();
    let is_ru = locale.map(|l| l.starts_with("ru")).unwrap_or(false);
    let empty_message = t(
        locale,
        "search.dictionary.pinRules.empty",
        "No pinned query rules configured yet.",
    )
    .to_string();
    if rows.is_empty() {
        return view! { <div class="rounded-xl border border-dashed border-border p-8 text-center text-sm text-muted-foreground">{empty_message}</div> }.into_any();
    }

    let columns = core::search_query_rule_grid_columns(locale);
    let search = RwSignal::new(String::new());
    let filters = RwSignal::new(ColumnFilters::new());
    let selection = RwSignal::new(RowSelection::new());
    let pagination = RwSignal::new(GridPagination::new(1, 10, rows.len() as u64));

    let rows_clone = rows.clone();
    let filtered_rows = Memo::new({
        let rows = rows_clone.clone();
        move |_| {
            let s_val = search.get();
            let search_term = if s_val.trim().is_empty() {
                None
            } else {
                Some(s_val.as_str())
            };
            let list = core::filter_search_query_rules(&rows, &filters.get(), search_term);
            pagination.update(|p| p.total = list.len() as u64);
            list
        }
    });

    let paged_rows = Memo::new(move |_| {
        let list = filtered_rows.get();
        let p = pagination.get();
        let start = (p.page.saturating_sub(1)) * p.page_size;
        list.into_iter()
            .skip(start)
            .take(p.page_size)
            .collect::<Vec<_>>()
    });

    let on_filters_change = Callback::new(move |new_filters: ColumnFilters| {
        filters.set(new_filters);
    });

    let cell_locale = ui_locale.clone();
    let cell_delete = delete_query_rule;

    let cell_renderer = Callback::new(
        move |(row, col_id): (core::SearchQueryRuleRowViewModel, String)| {
            match col_id.as_str() {
            "query" => view! {
                <div>
                    <div class="font-medium text-card-foreground">{row.query_text}</div>
                    <div class="mt-0.5 text-xs text-muted-foreground">{row.query_normalized}</div>
                </div>
            }.into_any(),
            "target" => view! {
                <div>
                    <div class="font-medium text-card-foreground">{row.title}</div>
                    <div class="mt-0.5 text-xs text-muted-foreground">{row.target_source_path}</div>
                </div>
            }.into_any(),
            "position" => view! {
                <span class="inline-flex rounded-full bg-accent/50 px-2 py-0.5 text-xs font-semibold text-accent-foreground">
                    {row.pinned_position}
                </span>
            }.into_any(),
            "updated_at" => view! { <span class="text-xs text-muted-foreground">{row.updated_at}</span> }.into_any(),
            "actions" => {
                let rule_id = row.id.clone();
                let on_del = cell_delete;
                let btn_locale = cell_locale.clone();
                view! {
                    <button
                        type="button"
                        class="inline-flex rounded-lg border border-border px-3 py-1 text-xs font-medium text-foreground transition hover:bg-accent disabled:opacity-50"
                        disabled=move || busy.get()
                        on:click=move |_| on_del.run(rule_id.clone())
                    >
                        {t(btn_locale.as_deref(), "search.action.delete", "Delete")}
                    </button>
                }.into_any()
            }
            _ => ().into_any(),
        }
        },
    );

    let rows_for_batch = rows.clone();
    let batch_delete = {
        let on_del = delete_query_rule;
        let rows_map = rows_for_batch.clone();
        Callback::new(move |_: MouseEvent| {
            let sel = selection.get();
            for item in &rows_map {
                if sel.is_selected(&item.id) {
                    on_del.run(item.id.clone());
                }
            }
            selection.update(|s| s.clear());
        })
    };

    view! {
        <div class="space-y-3">
            <div class="flex flex-col sm:flex-row gap-3">
                <div class="flex-1">
                    <input
                        type="text"
                        placeholder={if is_ru { "Поиск по правилам закрепления..." } else { "Search pinned rules..." }}
                        class="w-full px-3 py-1.5 border rounded-xl shadow-sm focus:ring-primary focus:border-primary text-sm bg-background border-border text-foreground placeholder:text-muted-foreground"
                        prop:value=move || search.get()
                        on:input=move |ev| search.set(event_target_value(&ev))
                    />
                </div>
            </div>

            <Show when=move || !selection.get().is_empty()>
                <div class="flex items-center justify-between gap-3 px-4 py-2.5 rounded-xl border border-destructive/20 bg-destructive/5 text-sm">
                    <span class="font-medium text-foreground">
                        {move || format!("{} {} {}", selection.get().count(), if is_ru { "выбрано" } else { "selected" }, if is_ru { "правил" } else { "rules" })}
                    </span>
                    <div class="flex items-center gap-2">
                        <button
                            type="button"
                            disabled=move || busy.get()
                            class="inline-flex items-center gap-1.5 rounded-lg border border-destructive/20 bg-destructive/10 px-3 py-1 text-xs font-semibold text-destructive hover:bg-destructive/20 disabled:opacity-50 transition-colors"
                            on:click=move |ev| batch_delete.run(ev)
                        >
                            {if is_ru { "Удалить выбранные" } else { "Delete Selected" }}
                        </button>
                        <button
                            type="button"
                            class="h-6 px-2.5 rounded-lg text-xs text-muted-foreground hover:text-foreground transition border border-border bg-background"
                            on:click=move |_| selection.update(|s| s.clear())
                        >
                            {if is_ru { "Снять выбор" } else { "Clear" }}
                        </button>
                    </div>
                </div>
            </Show>

            <DataGrid
                aria_label=t(locale, "search.queryRules.table", "Query rules")
                columns=columns
                data=Signal::derive(move || paged_rows.get())
                key_fn=|row: &core::SearchQueryRuleRowViewModel| row.id.clone()
                cell_renderer=cell_renderer
                empty_message=empty_message
                selection=selection
                pagination=pagination
                filters=filters
                on_filter_change=on_filters_change
                on_row_click=Callback::new(|_| ())
            />
        </div>
    }
    .into_any()
}

#[component]
fn DiagnosticsCard(
    diagnostics: SearchDiagnosticsPayload,
    ui_locale: Option<String>,
) -> impl IntoView {
    let locale = ui_locale.as_deref();
    let labels = core::SearchDiagnosticsLabels {
        healthy: t(locale, "search.state.healthy", "healthy"),
        inconsistent: t(locale, "search.state.inconsistent", "inconsistent"),
        lagging: t(locale, "search.state.lagging", "lagging"),
        not_indexed_yet: t(locale, "search.common.notIndexedYet", "not indexed yet"),
        newest_indexed: t(locale, "search.diagnostics.newestIndexed", "Newest indexed"),
    };
    let view_model = core::build_search_diagnostics_card_view_model(diagnostics, &labels);
    view! { <article class="rounded-2xl border border-border bg-card p-5 shadow-sm">
        <div class="text-xs font-medium uppercase tracking-[0.2em] text-muted-foreground">{t(locale, "search.diagnostics.indexState", "Index state")}</div>
        <div class="mt-3"><span class=format!("inline-flex rounded-full border px-3 py-1 text-xs font-semibold {}", view_model.badge_class)>{view_model.state_label}</span></div>
        <p class="mt-3 text-sm text-muted-foreground">{view_model.newest_indexed_summary}</p>
    </article> }
}

#[component]
fn InfoCard<T, U>(title: T, value: U, detail: String) -> impl IntoView
where
    T: IntoView + 'static,
    U: IntoView + 'static,
{
    view! { <article class="rounded-2xl border border-border bg-card p-5 shadow-sm"><div class="text-xs font-medium uppercase tracking-[0.2em] text-muted-foreground">{title}</div><div class="mt-2 text-lg font-semibold text-card-foreground">{value}</div><p class="mt-2 text-sm text-muted-foreground">{detail}</p></article> }
}

#[component]
fn FacetCard(facet: SearchFacetGroup) -> impl IntoView {
    view! { <article class="rounded-xl border border-border bg-background p-4"><div class="text-sm font-semibold capitalize text-card-foreground">{core::facet_display_name(&facet.name)}</div><div class="mt-3 flex flex-wrap gap-2">{facet.buckets.into_iter().map(|bucket| view! { <span class="inline-flex items-center rounded-full border border-border px-3 py-1 text-xs font-medium text-muted-foreground">{core::facet_bucket_display_label(&bucket.value, bucket.label.as_deref(), bucket.count)}</span> }).collect_view()}</div></article> }
}
