use leptos::prelude::*;
use leptos_router::components::A;
use leptos_ui_routing::{mounted_href, use_route_query_value};
use rustok_auth_ui::ui::leptos::hooks::{use_current_user, use_tenant, use_token};
use rustok_grid_leptos::{GridExportColumn, prelude::*};
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{Button, Input, Textarea};

use crate::core::{
    WorkflowRowViewModel, WorkflowStatusPresentation, filter_workflows,
    workflow_admin_transport_context, workflow_error_view_model, workflow_grid_columns,
    workflow_row_view_model,
};
use crate::i18n::t;
use crate::model::WorkflowSummary;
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
    let selected = use_route_query_value("workflow_id");
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale = route_context.locale.clone();
    let badge = t(locale.as_deref(), "workflow.badge", "workflow");
    let title = t(locale.as_deref(), "workflow.title", "Workflow");
    let subtitle = t(
        locale.as_deref(),
        "workflow.subtitle",
        "Inspect process definitions, execution history and pending waits.",
    );
    let section_title = t(locale.as_deref(), "workflow.section.title", "Workflows");
    let section_subtitle = t(
        locale.as_deref(),
        "workflow.section.subtitle",
        "Select a process to inspect its journal.",
    );
    let load_workflows_error = t(
        locale.as_deref(),
        "workflow.error.loadWorkflows",
        "Failed to load workflows",
    );
    let workflows_resource = loaded_resource(
        move || (token.get(), tenant.get(), operator.get().map(|u| u.id)),
        move |(token_value, tenant_value, actor)| async move {
            transport::fetch_workflows(
                workflow_admin_transport_context(token_value, tenant_value),
                actor,
            )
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
            </header>

            {move || selected.get().map(|id| view!{<Journal id/>})}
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
fn WorkflowList(workflows: Vec<WorkflowSummary>, layout_key: Option<String>) -> impl IntoView {
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let is_ru = locale
        .as_deref()
        .map(|s| s.starts_with("ru"))
        .unwrap_or(false);
    let empty_message = t(locale.as_deref(), "workflow.empty", "No workflows yet.");
    let details_label = t(
        locale.as_deref(),
        "workflow.table.details",
        "View details ->",
    );
    let clear_label = StoredValue::new(t(locale.as_deref(), "workflow.table.clear", "Clear"));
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
                let detail_href = mounted_href(&item.detail_href);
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
                let detail_href = mounted_href(&item.detail_href);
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
                    <Button on_click=Box::new(move || selection.update(|s|s.clear()))>{clear_label.get_value()}</Button>
                </div>
            </Show>

            <div class="flex items-center justify-between gap-4">
                <Input placeholder=search_placeholder.clone() value=search set_value=set_search on_change=Callback::new(move |_:String|pagination.update(|page|page.set_page(1)))/>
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

use crate::model::{JournalRequest, PendingWait};

#[component]
fn Journal(id: String) -> impl IntoView {
    let token = use_token();
    let tenant = use_tenant();
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let entry = loaded_resource(
        move || (token.get(), tenant.get(), id.clone()),
        move |(token, tenant, id)| {
            transport::inspect(workflow_admin_transport_context(token, tenant), id)
        },
    );
    let reload = Callback::new(move |_: ()| entry.refetch());
    let runs = t(locale.as_deref(), "workflow.runs", "Executions");
    let revisions = t(locale.as_deref(), "workflow.versions", "Versions");
    let missing = t(locale.as_deref(), "workflow.missing", "Process not found");
    view! {
     <section class="rounded-xl border p-4 space-y-3">
      <A href=mounted_href("/modules/workflow")>{t(locale.as_deref(),"workflow.openOverview","Open overview")}</A>
      <Suspense fallback=||view!{<p>"…"</p>}>
       {move||entry.get().map(|result|{
         let journal=match result{Ok(value)=>value,Err(error)=>return view!{<p role="alert">{error}</p>}.into_any()};
         let Some(workflow)=journal.workflow else{return view!{<p>{missing.clone()}</p>}.into_any()};
         view!{
          <h2 class="text-xl font-semibold">{workflow.name}</h2>
          <ol>{workflow.steps.into_iter().map(|s|view!{<li>{s.position}" · "{s.step_type}" · "{s.on_error}</li>}).collect_view()}</ol>
          <h3 class="font-semibold">{runs.clone()}</h3>
          {journal.workflow_executions.into_iter().map(|run|{
            let controllable=crate::core::can_control(&run.status);
            let review=matches!(run.status.as_str(), "RECONCILIATION_REQUIRED" | "FAILED");
            view!{<details class="py-2 border-b">
             <summary>{run.started_at}" · "{run.status}" · "{run.id.clone()}</summary>
             <p>{run.error}</p>
             <ol>{run.step_executions.into_iter().map(|s|view!{<li>{s.step_id}" · "{s.status}" "{s.error}</li>}).collect_view()}</ol>
             {(controllable || review).then(||view!{<Controls id=run.id reload review/>})}
            </details>}
          }).collect_view()}
          <h3 class="font-semibold">{revisions.clone()}</h3>
          <ol>{journal.workflow_versions.into_iter().map(|v|view!{<li>"v"{v.version}" · "{v.created_at}</li>}).collect_view()}</ol>
         }.into_any()
       })}
      </Suspense>
     </section>
    }
}

#[component]
fn Controls(id: String, reload: Callback<()>, review: bool) -> impl IntoView {
    let token = use_token();
    let tenant = use_tenant();
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let (payload, set_payload) = signal("{}".to_owned());
    let pending = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let wait = RwSignal::new(None::<PendingWait>);
    let manage = RwSignal::new(false);
    let review_pending = RwSignal::new(false);
    let review_detail = RwSignal::new(None::<String>);
    let (evidence, set_evidence) = signal(String::new());
    let fenced = RwSignal::new(false);
    let no_review = StoredValue::new(t(
        locale.as_deref(),
        "workflow.noReview",
        "No continuation review available",
    ));
    let confirm = RwSignal::new(false);
    let issue = Callback::new(move |command: Result<JournalRequest, String>| {
        if pending.get_untracked() {
            return;
        }
        confirm.set(false);
        let op = match command {
            Ok(op) => op,
            Err(message) => {
                error.set(Some(message));
                return;
            }
        };
        let ctx = workflow_admin_transport_context(token.get_untracked(), tenant.get_untracked());
        pending.set(true);
        error.set(None);
        leptos::task::spawn_local(async move {
            let result = transport::journal(ctx.clone(), op).await;
            if token.try_get_untracked() != Some(ctx.token)
                || tenant.try_get_untracked() != Some(ctx.tenant_slug)
            {
                return;
            }
            pending.try_set(false);
            match result {
                Ok(data) if data["accepted"] == true => reload.run(()),
                Ok(data) if data.get("workflowPendingWait").is_some() => {
                    if review {
                        let record = &data["workflowExecutionReview"];
                        review_pending.set(record["pending"] == true);
                        review_detail.set(
                            match (record["actor_id"].as_str(), record["closed_at"].as_str()) {
                                (Some(actor), Some(time)) => Some(format!("{actor} · {time}")),
                                _ if record.is_null() => Some(no_review.get_value()),
                                _ => None,
                            },
                        );
                    }
                    match crate::core::parse_wait(data) {
                        Ok((waiting, allowed)) => {
                            wait.set(waiting);
                            manage.set(allowed);
                        }
                        Err(message) => error.set(Some(message)),
                    }
                }
                Ok(_) => error.set(Some("Request not confirmed".into())),
                Err(message) => error.set(Some(message)),
            }
        });
    });
    let run = StoredValue::new(id);
    let busy = Signal::derive(move || pending.get());
    let send = StoredValue::new(t(locale.as_deref(), "workflow.signal", "Send signal"));
    let cancel = StoredValue::new(t(locale.as_deref(), "workflow.cancel", "Cancel execution"));
    let close = StoredValue::new(t(locale.as_deref(), "workflow.closeRun", "Close as failed"));
    let attest = StoredValue::new(t(
        locale.as_deref(),
        "workflow.attest",
        "I stopped the previous worker and verified all effects",
    ));
    let prompt = StoredValue::new(t(
        locale.as_deref(),
        "workflow.evidence",
        "Evidence without secrets (32–2048 bytes)",
    ));
    let disable_close = Signal::derive(move || {
        pending.get() || !fenced.get() || !(32..=2048).contains(&evidence.get().trim().len())
    });
    let confirm_label = StoredValue::new(t(
        locale.as_deref(),
        "workflow.confirm",
        "Confirm cancellation",
    ));
    view! {
    <div class="space-y-2">
    <Button disabled=busy on_click=Box::new(move||issue.run(Ok(JournalRequest::Wait(run.get_value()))))>{if review {t(locale.as_deref(),"workflow.review","Review interruption")} else {t(locale.as_deref(),"workflow.inspect","Inspect wait")}}</Button>
    {move||wait.get().map(|value|view!{<p>{value.wake_at}" "{value.signal}</p>})}
    {move||wait.get().filter(|v|manage.get()&&v.signal.is_some()).map(|waiting|view!{
      <Textarea value=payload set_value=set_payload aria_label="JSON"/>
      <Button disabled=busy on_click=Box::new(move||issue.run(crate::core::signal_request(&run.get_value(),&waiting,&payload.get_untracked())))>{send.get_value()}</Button>
    })}
    <p>{move||review_detail.get()}</p>
    {move||(review && manage.get() && review_pending.get()).then(||view!{
      <p>{prompt.get_value()}</p>
      <Textarea value=evidence set_value=set_evidence aria_label="Evidence"/>
      <label><input type="checkbox" prop:checked=move||fenced.get() on:change=move|ev|fenced.set(event_target_checked(&ev))/> {attest.get_value()}</label>
      <Button disabled=disable_close on_click=Box::new(move||issue.run(Ok(JournalRequest::CloseInterrupted {
        execution_id: run.get_value(), evidence: evidence.get_untracked(), prior_worker_fenced: fenced.get_untracked()
      })))>{close.get_value()}</Button>
    })}
    {move||(!review && manage.get()).then(||view!{
      <Button disabled=busy on_click=Box::new(move||{if confirm.get_untracked(){issue.run(Ok(JournalRequest::Cancel(run.get_value())))}else{confirm.set(true)}})>{move || if confirm.get(){confirm_label.get_value()}else{cancel.get_value()}}</Button>
    })}
    <p role="alert">{move||error.get()}</p>
    </div>}
}
