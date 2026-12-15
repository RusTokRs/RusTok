use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::components::A;
use rustok_auth_ui::ui::leptos::hooks::{use_current_user, use_tenant, use_token};
use rustok_grid_leptos::{GridExportColumn, prelude::*};
use rustok_ui_core::UiRouteContext;

use crate::core::{
    WorkflowRowViewModel, WorkflowStatusPresentation, filter_workflows,
    workflow_admin_nav_view_model, workflow_admin_transport_context, workflow_error_view_model,
    workflow_grid_columns, workflow_row_view_model, workflow_template_card_view_model,
    workflow_template_create_command,
};
use crate::i18n::t;
use crate::model::{WorkflowSummary, WorkflowTemplateDto};
use crate::transport;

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
pub fn WorkflowAdmin() -> impl IntoView {
    let token = use_token();
    let tenant = use_tenant();
    let operator = use_current_user();
    let layout_key = Memo::new(move |_| {
        let tenant = tenant.get()?;
        let operator = operator.get()?;
        Some(format!("leptos-admin:{tenant}:{}:workflow", operator.id))
    });
    let (refresh_nonce, set_refresh_nonce) = signal(0_u64);
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale = route_context.locale.clone();
    let badge = t(locale.as_deref(), "workflow.badge", "workflow");
    let title = t(locale.as_deref(), "workflow.title", "Workflow Automation");
    let subtitle = t(
        locale.as_deref(),
        "workflow.subtitle",
        "Module-owned admin surface for workflow templates and automation overview.",
    );
    let open_overview = t(locale.as_deref(), "workflow.openOverview", "Open overview");
    let open_templates = t(
        locale.as_deref(),
        "workflow.openTemplates",
        "Open templates",
    );
    let section_title = t(locale.as_deref(), "workflow.section.title", "Workflows");
    let section_subtitle = t(
        locale.as_deref(),
        "workflow.section.subtitle",
        "This root page is now published from the module crate instead of being wired manually in apps/admin.",
    );
    let load_workflows_error = t(
        locale.as_deref(),
        "workflow.error.loadWorkflows",
        "Failed to load workflows",
    );
    let showing_templates = route_context.subpath_matches("templates");
    let nav =
        workflow_admin_nav_view_model(route_context.route_segment.as_deref(), showing_templates);

    let workflows_resource = loaded_resource(
        move || (token.get(), tenant.get(), refresh_nonce.get()),
        move |(token_value, tenant_value, _)| async move {
            transport::fetch_workflows(workflow_admin_transport_context(token_value, tenant_value))
                .await
        },
    );

    view! {
        <div class="space-y-6">
            <header class="flex flex-col gap-4 rounded-2xl border border-border bg-card p-6 shadow-sm lg:flex-row lg:items-start lg:justify-between">
                <div class="space-y-2">
                    <span class="inline-flex items-center rounded-full border border-border px-3 py-1 text-xs font-medium text-muted-foreground">
                        {badge.clone()}
                    </span>
                    <h1 class="text-2xl font-semibold text-card-foreground">
                        {title.clone()}
                    </h1>
                    <p class="max-w-2xl text-sm text-muted-foreground">
                        {subtitle.clone()}
                    </p>
                </div>
                <div class="flex flex-wrap gap-2">
                    <A
                        href=nav.toggle_href.clone()
                        attr:class="inline-flex items-center gap-2 rounded-lg border border-border px-4 py-2 text-sm font-medium text-foreground transition hover:bg-accent hover:text-accent-foreground"
                    >
                        {if showing_templates {
                            open_overview.clone()
                        } else {
                            open_templates.clone()
                        }}
                    </A>
                </div>
            </header>

            <Show when=move || showing_templates>
                <div class="rounded-2xl border border-border bg-card p-6 shadow-sm">
                    <TemplateGallery
                        token=token.get()
                        tenant_slug=tenant.get()
                        on_created=Callback::new(move |_| {
                            set_refresh_nonce.update(|value| *value += 1);
                        })
                    />
                </div>
            </Show>

            <section class="rounded-2xl border border-border bg-card p-6 shadow-sm">
                <div class="mb-4 flex items-center justify-between gap-3">
                    <div>
                        <h2 class="text-lg font-semibold text-card-foreground">
                            {section_title.clone()}
                        </h2>
                        <p class="text-sm text-muted-foreground">
                            {section_subtitle.clone()}
                        </p>
                    </div>
                </div>

                <Suspense
                    fallback=move || view! {
                        <div class="space-y-2">
                            {(0..4).map(|_| view! {
                                <div class="h-14 animate-pulse rounded-xl bg-muted"></div>
                            }).collect_view()}
                        </div>
                    }
                >
                    {move || {
                        let load_workflows_error = load_workflows_error.clone();
                        workflows_resource.get().map(|result| {
                            match result {
                                Ok(workflows) => view! {
                                    <WorkflowList workflows layout_key=layout_key.get() />
                                }.into_any(),
                                Err(err) => view! {
                                    <div class="rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">
                                        {workflow_error_view_model(&load_workflows_error, err).message}
                                    </div>
                                }.into_any(),
                            }
                        })
                    }}
                </Suspense>
            </section>
        </div>
    }
}

#[component]
fn WorkflowList(
    workflows: Vec<WorkflowSummary>,
    layout_key: Option<String>,
) -> impl IntoView {
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let is_ru = locale
        .as_deref()
        .map(|s| s.starts_with("ru"))
        .unwrap_or(false);
    let empty_message = t(
        locale.as_deref(),
        "workflow.empty",
        "No workflows yet. Start with a template or open the legacy workflow screens.",
    );
    let details_label = t(
        locale.as_deref(),
        "workflow.table.details",
        "View details ->",
    );
    let clear_label = t(locale.as_deref(), "workflow.table.clear", "Clear");
    let search_placeholder = t(
        locale.as_deref(),
        "workflow.search.placeholder",
        "Search by name...",
    );

    if workflows.is_empty() {
        return view! {
            <div class="rounded-xl border border-dashed border-border p-12 text-center">
                <p class="text-sm text-muted-foreground">
                    {empty_message}
                </p>
            </div>
        }
        .into_any();
    }

    let items = workflows
        .into_iter()
        .map(workflow_row_view_model)
        .collect::<Vec<_>>();

    let mut columns = workflow_grid_columns(locale.as_deref());
    columns.insert(0, GridColumnDef::checkbox());
    let export_columns = vec![
        GridExportColumn {
            id: "name".into(),
            value: Callback::new(|row: WorkflowRowViewModel| row.name),
        },
        GridExportColumn {
            id: "status".into(),
            value: Callback::new(move |row: WorkflowRowViewModel| {
                t(
                    locale.as_deref(),
                    row.status.i18n_key,
                    row.status.fallback_label,
                )
            }),
        },
        GridExportColumn {
            id: "failures".into(),
            value: Callback::new(|row: WorkflowRowViewModel| row.failure_count),
        },
        GridExportColumn {
            id: "updated_at".into(),
            value: Callback::new(|row: WorkflowRowViewModel| row.updated_at),
        },
    ];
    let filters = RwSignal::new(ColumnFilters::new());
    let selection = RwSignal::new(RowSelection::new());
    let pagination = RwSignal::new(GridPagination::new(1, 10, items.len() as u64));
    let (search, set_search) = signal(String::new());

    let filtered_items = Memo::new(move |_| {
        let current_filters = filters.get();
        let search_term = search.get();
        let list = filter_workflows(
            &items,
            &current_filters,
            if search_term.trim().is_empty() {
                None
            } else {
                Some(search_term.trim())
            },
        );
        pagination.update(|p| p.total = list.len() as u64);
        list
    });

    let on_filters_change = Callback::new(move |new_filters: ColumnFilters| {
        filters.set(new_filters);
    });

    let cell_details_label = details_label.clone();
    let cell_renderer = Callback::new(move |(item, col_id): (WorkflowRowViewModel, String)| {
        match col_id.as_str() {
            "name" => {
                let name = item.name.clone();
                let detail_href = item.detail_href.clone();
                view! {
                    <A href=detail_href>
                        <span class="font-medium text-foreground hover:text-primary hover:underline">
                            {name}
                        </span>
                    </A>
                }
                .into_any()
            }
            "status" => {
                let status = item.status.clone();
                view! {
                    <StatusBadge status=status />
                }
                .into_any()
            }
            "failures" => {
                let failures = item.failure_count.clone();
                view! {
                    <span class="text-xs font-mono text-muted-foreground">
                        {failures}
                    </span>
                }
                .into_any()
            }
            "updated_at" => {
                let updated = item
                    .updated_at
                    .split('T')
                    .next()
                    .unwrap_or(item.updated_at.as_str())
                    .to_string();
                view! {
                    <span class="text-xs text-muted-foreground font-mono">
                        {updated}
                    </span>
                }
                .into_any()
            }
            "actions" => {
                let detail_href = item.detail_href.clone();
                let label = cell_details_label.clone();
                view! {
                    <div class="flex items-center justify-end">
                        <A href=detail_href>
                            <span class="text-xs font-medium text-primary hover:underline">
                                {label}
                            </span>
                        </A>
                    </div>
                }
                .into_any()
            }
            _ => ().into_any(),
        }
    });

    view! {
        <div class="space-y-4">
            <Show when=move || !selection.get().is_empty()>
                <div class="flex items-center justify-between gap-3 px-4 py-2.5 rounded-xl border border-primary/20 bg-primary/5 text-sm">
                    <span class="font-medium text-foreground">
                        {move || format!("{} {}", selection.get().count(), if is_ru { "выбрано процессов" } else { "workflows selected" })}
                    </span>
                    <button
                        type="button"
                        class="h-6 px-2.5 rounded-lg text-xs text-muted-foreground hover:text-foreground transition border border-border bg-background"
                        on:click=move |_| selection.update(|s| s.clear())
                    >
                        {clear_label.clone()}
                    </button>
                </div>
            </Show>

            <div class="flex items-center justify-between gap-4">
                <input
                    type="text"
                    placeholder=search_placeholder.clone()
                    class="w-full max-w-xs px-3 py-1.5 border border-border rounded-lg text-sm bg-background text-foreground"
                    prop:value=move || search.get()
                    on:input=move |ev| {
                        pagination.update(|page| page.set_page(1));
                        set_search.set(event_target_value(&ev));
                    }
                />
                <span class="text-xs text-muted-foreground whitespace-nowrap">
                    {move || format!("{}: {}", if is_ru { "Всего процессов" } else { "Total workflows" }, pagination.get().total)}
                </span>
            </div>

            <DataGrid
                columns=columns
                layout_key=layout_key
                sticky_header=true
                sticky_start_column=String::from("name")
                sticky_end_column=String::from("actions")
                data=Signal::derive(move || filtered_items.get())
                key_fn=|item: &WorkflowRowViewModel| item.id.clone()
                cell_renderer=cell_renderer
                empty_message=empty_message
                selection=selection
                pagination=pagination
                enable_select_all_results=true
                export_columns=export_columns
                filters=filters
                on_filter_change=on_filters_change
            />
        </div>
    }
    .into_any()
}

#[component]
fn StatusBadge(status: WorkflowStatusPresentation) -> impl IntoView {
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let label = t(locale.as_deref(), status.i18n_key, status.fallback_label);
    let class_name = status.class_name;

    view! {
        <span class=format!("inline-flex rounded-full px-2.5 py-0.5 text-xs font-semibold {class_name}")>
            {label}
        </span>
    }
}

#[component]
fn TemplateGallery(
    token: Option<String>,
    tenant_slug: Option<String>,
    on_created: Callback<String>,
) -> impl IntoView {
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let templates_title = t(
        locale.as_deref(),
        "workflow.templates.title",
        "Workflow Templates",
    );
    let templates_subtitle = t(
        locale.as_deref(),
        "workflow.templates.subtitle",
        "Create a workflow from a starter template directly from the module package.",
    );
    let default_name_prefix = t(
        locale.as_deref(),
        "workflow.template.defaultNamePrefix",
        "Workflow from",
    );
    let load_templates_error = t(
        locale.as_deref(),
        "workflow.error.loadTemplates",
        "Failed to load templates",
    );
    let create_template_error = t(
        locale.as_deref(),
        "workflow.error.createTemplate",
        "Failed to create workflow from template",
    );
    let (pending_id, set_pending_id) = signal(Option::<String>::None);
    let (name_input, set_name_input) = signal(String::new());
    let (action_error, set_action_error) = signal(Option::<String>::None);

    let token_for_templates = token.clone();
    let tenant_for_templates = tenant_slug.clone();
    let templates_resource = loaded_resource(
        move || (token_for_templates.clone(), tenant_for_templates.clone()),
        move |(token_value, tenant_value)| async move {
            transport::fetch_templates(workflow_admin_transport_context(token_value, tenant_value))
                .await
        },
    );

    view! {
        <div class="space-y-4">
            <div class="space-y-1">
                <h2 class="text-lg font-semibold text-card-foreground">
                    {templates_title}
                </h2>
                <p class="text-sm text-muted-foreground">
                    {templates_subtitle}
                </p>
            </div>

            <Show when=move || action_error.get().is_some()>
                <div class="rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">
                    {
                        let create_template_error = create_template_error.clone();
                        move || {
                            let err_msg = action_error.get().unwrap_or_default();
                            workflow_error_view_model(&create_template_error, err_msg).message
                        }
                    }
                </div>
            </Show>

            <Suspense fallback=move || view! {
                <div class="grid grid-cols-1 gap-3 sm:grid-cols-2">
                    {(0..4).map(|_| view! {
                        <div class="h-28 animate-pulse rounded-xl bg-muted"></div>
                    }).collect_view()}
                </div>
            }>
                {move || {
                    let pending = pending_id.get();
                    let current_name = name_input.get();

                    templates_resource.get().map(|result| {
                        match result {
                            Ok(templates) => view! {
                                <div class="grid grid-cols-1 gap-3 sm:grid-cols-2">
                                    {templates.into_iter().map(|template| {
                                        let template_id = template.id.clone();
                                        let token_for_request = token.clone();
                                        let tenant_for_request = tenant_slug.clone();
                                        let is_pending = pending.as_deref() == Some(template_id.as_str());
                                        let default_name_prefix = default_name_prefix.clone();

                                        view! {
                                            <TemplateCard
                                                template=template
                                                is_pending=is_pending
                                                name=current_name.clone()
                                                on_name_change=Callback::new(move |value| set_name_input.set(value))
                                                on_use=Callback::new(move |_| {
                                                    set_action_error.set(None);
                                                    let context = workflow_admin_transport_context(
                                                        token_for_request.clone(),
                                                        tenant_for_request.clone(),
                                                    );
                                                    let template_id = template_id.clone();
                                                    let command = workflow_template_create_command(
                                                        &template_id,
                                                        &name_input.get_untracked(),
                                                        &default_name_prefix,
                                                    );
                                                    set_pending_id.set(Some(command.template_id.clone()));

                                                    spawn_local(async move {
                                                        match transport::create_from_template(context, command).await {
                                                            Ok(workflow_id) => {
                                                                set_pending_id.set(None);
                                                                set_name_input.set(String::new());
                                                                set_action_error.set(None);
                                                                on_created.run(workflow_id);
                                                            }
                                                            Err(err) => {
                                                                set_pending_id.set(None);
                                                                set_action_error.set(Some(err.to_string()));
                                                            }
                                                        }
                                                    });
                                                })
                                            />
                                        }
                                    }).collect_view()}
                                </div>
                            }.into_any(),
                            Err(err) => view! {
                                <div class="rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">
                                    {workflow_error_view_model(&load_templates_error, err).message}
                                </div>
                            }.into_any(),
                        }
                    })
                }}
            </Suspense>
        </div>
    }
}

#[component]
fn TemplateCard(
    template: WorkflowTemplateDto,
    is_pending: bool,
    name: String,
    on_name_change: Callback<String>,
    on_use: Callback<()>,
) -> impl IntoView {
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let placeholder = t(
        locale.as_deref(),
        "workflow.template.placeholder",
        "Workflow name...",
    );
    let use_label = t(locale.as_deref(), "workflow.template.use", "Use");
    let pending_label = t(locale.as_deref(), "workflow.template.pending", "...");
    let template = workflow_template_card_view_model(template);
    let category_color = template.category_class_name;

    view! {
        <div class="flex flex-col gap-2 rounded-xl border border-border bg-background p-4">
            <div class="flex items-start justify-between gap-2">
                <span class=format!("rounded-full px-2 py-0.5 text-xs font-medium {category_color}")>
                    {template.category.clone()}
                </span>
            </div>
            <h3 class="text-sm font-semibold text-foreground leading-tight">{template.name.clone()}</h3>
            <p class="text-xs text-muted-foreground line-clamp-2">{template.description.clone()}</p>
            <div class="mt-auto flex gap-2 pt-2">
                <input
                    type="text"
                    placeholder=placeholder
                    class="flex-1 min-w-0 rounded-lg border border-input bg-background px-2 py-1 text-xs"
                    prop:value=name
                    on:input=move |ev| on_name_change.run(event_target_value(&ev))
                />
                <button
                    on:click=move |_| on_use.run(())
                    disabled=is_pending
                    class="rounded-lg bg-primary px-3 py-1 text-xs font-medium text-primary-foreground hover:bg-primary/90 disabled:opacity-50"
                >
                    {if is_pending {
                        pending_label
                    } else {
                        use_label
                    }}
                </button>
            </div>
        </div>
    }
}
