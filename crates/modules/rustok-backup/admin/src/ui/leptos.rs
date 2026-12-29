use crate::{
    core,
    i18n::t,
    model::{BackupArchiveSummary, CatalogPage},
    transport,
};
use leptos::prelude::*;
use leptos_ui_routing::{use_route_query_value, use_route_query_writer};
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_grid_leptos::{DataGrid, GridCursorPagination};
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{Button, Card, CardContent, CardHeader, CardTitle};

#[component]
pub fn BackupAdmin() -> impl IntoView {
    let locale = StoredValue::new(use_context::<UiRouteContext>().unwrap_or_default().locale);
    let text = move |key: &str, fallback: &str| t(locale.get_value().as_deref(), key, fallback);
    let auth = StoredValue::new(use_auth());
    let path = transport::selected_path(use_context::<rustok_ui_transport::UiTransportPath>());
    let token = use_token();
    let tenant = use_tenant();
    let scope = Memo::new(move |_| {
        auth.with_value(|auth| {
            let scope = auth.client_scope();
            scope.is_ready().then_some(scope.generation)
        })
    });
    let selected = use_route_query_value(core::ARCHIVE_QUERY_KEY);
    let writer = StoredValue::new(use_route_query_writer());
    let close_review = move || {
        if selected.get_untracked().is_some() {
            writer.with_value(|writer| writer.clear_key(core::ARCHIVE_QUERY_KEY));
        }
    };
    let open_review = Callback::new(move |digest: String| {
        writer.with_value(|writer| writer.replace_value(core::ARCHIVE_QUERY_KEY, digest));
    });
    let page = RwSignal::new(CatalogPage::default());
    let revision = RwSignal::new(0_u64);
    let source = move || (scope.get(), page.get(), revision.get());
    Effect::new(move |_| {
        scope.track();
        page.set(CatalogPage::default());
    });
    // Never serialize privileged rows into SSR HTML: load after hydration,
    // and display only a response for the current session/cursor/revision.
    let result = LocalResource::new(move || {
        let key = source();
        let token = token.get();
        let tenant = tenant.get();
        async move {
            key.0?;
            let response =
                transport::fetch_overview(path, key.1.request(), token, tenant, locale.get_value())
                    .await;
            Some((key, response))
        }
    });
    view! {
        <section class="space-y-4">
            <header class="flex flex-wrap items-center justify-between gap-2">
                <div>
                    <h1 class="text-2xl font-bold">{text("backup-title","Backups")}</h1>
                    <p class="text-sm text-muted-foreground">{text("backup-description","Installation-wide registered archives and schedule. Read only.")}</p>
                </div>
                <Button on_click=Box::new(move || {
                    close_review();
                    page.set(CatalogPage::default());
                    revision.update(|n| *n = n.saturating_add(1));
                })>{text("backup-refresh","Refresh")}</Button>
            </header>
            <Suspense fallback=move || view! { <p role="status">{text("backup-interactive","Open the interactive Admin to load the catalog.")}</p> }>
            {move || {
                let key = source();
                if key.0.is_none() {
                    return view! { <p role="alert">{text("backup-forbidden","Host operator authority required.")}</p> }.into_any();
                }
                let Some((_, outcome)) = result.get().flatten().filter(|(observed,_)| *observed == key) else {
                    return view! { <p role="status">{text("backup-loading","Loading backup catalog…")}</p> }.into_any();
                };
                match outcome {
                    Err(error) => view! { <p role="alert" class="text-destructive">{core::error_text(locale.get_value().as_deref(),error)}</p> }.into_any(),
                    Ok(overview) => {
                        let navigation = GridCursorPagination {
                            on_previous: key.1.has_previous().then(|| Callback::new(move |()| { close_review(); page.update(CatalogPage::previous); })),
                            on_next: overview.next_after.map(|cursor| Callback::new(move |()| { close_review(); page.update(|current| current.next(cursor.clone())); })),
                        };
                        let schedule_status = match &overview.schedule {
                            None => text("backup-unconfigured","Not configured"),
                            Some(schedule) if schedule.enabled => text("backup-enabled","Enabled"),
                            Some(_) => text("backup-paused","Paused"),
                        };
                        let interval = overview.schedule.map(|schedule| schedule.interval_hours.to_string()).unwrap_or_else(|| "—".to_owned());
                        let due = overview.due_epoch.unwrap_or_else(|| "—".to_owned());
                        let claim = overview.outstanding.map(|claim| format!("{} ({})",claim.claim_id,claim.due_epoch)).unwrap_or_else(|| "—".to_owned());
                        view! {
                            <Card>
                                <CardHeader><CardTitle>{text("backup-schedule","Schedule")}</CardTitle></CardHeader>
                                <CardContent>
                                    <dl class="grid grid-cols-[1fr_auto] gap-2 text-sm">
                                        <dt>{text("backup-status","Status")}</dt><dd>{schedule_status}</dd>
                                        <dt>{text("backup-interval","Interval (hours)")}</dt><dd>{interval}</dd>
                                        <dt>{text("backup-due","Due slot (UTC epoch seconds)")}</dt><dd>{due}</dd>
                                        <dt>{text("backup-claim","Unresolved scheduled claim (UTC epoch seconds)")}</dt><dd class="break-all">{claim}</dd>
                                    </dl>
                                </CardContent>
                            </Card>
                            <ArchiveGrid records=overview.records navigation=navigation locale=locale.get_value() on_review=open_review />
                            {move || selected.get().map(|digest| {
                                view! { <super::restore_review::RestoreReviewPanel digest=digest path=path locale=locale.get_value() on_close=Callback::new(move |()| close_review()) /> }
                            })}
                        }.into_any()
                    }
                }
            }}
            </Suspense>
            <super::manual::ManualCapturePanel scope=scope path=path locale=locale.get_value() on_published=Callback::new(move |()| { close_review(); page.set(CatalogPage::default()); revision.update(|n| *n = n.saturating_add(1)); }) />
            <super::schedule::ScheduleEditor scope=scope path=path locale=locale.get_value() on_changed=Callback::new(move |()| { close_review(); revision.update(|n| *n = n.saturating_add(1)); }) />
        </section>
    }
}

#[component]
fn ArchiveGrid(
    records: Vec<BackupArchiveSummary>,
    navigation: GridCursorPagination,
    locale: Option<String>,
    on_review: Callback<String>,
) -> impl IntoView {
    let columns = core::columns(locale.as_deref());
    let renderer = Callback::new(move |(row, column): (BackupArchiveSummary, String)| {
        if column == "digest" {
            let digest = row.archive_sha256;
            let action_digest = digest.clone();
            return view! { <Button class="font-mono whitespace-normal break-all" on_click=Box::new(move || on_review.run(action_digest.clone()))>{digest}</Button> }.into_any();
        }
        let value = core::cell(row, &column);
        view! { <span class="break-all">{value}</span> }.into_any()
    });
    view! {
        <p class="text-sm text-muted-foreground">{t(locale.as_deref(),"backup-review-open","Select an archive digest to review its modules.")}</p>
        <DataGrid columns=columns
            data=RwSignal::new(records).into()
            key_fn=|row: &BackupArchiveSummary| row.archive_sha256.clone()
            cell_renderer=renderer
            aria_label=t(locale.as_deref(),"backup-title","Backups")
            empty_message=t(locale.as_deref(),"backup-empty","No registered backups.")
            messages=rustok_grid::GridMessages::for_locale(locale.as_deref())
            cursor_pagination=navigation
        />
    }
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;

    #[test]
    fn shared_grid_renders_exact_catalog_page_and_russian_labels() {
        any_spawner::Executor::init_futures_executor().expect("initialize grid test executor");
        let owner = Owner::new();
        owner.with(|| {
            let records = (0..25).map(|index| BackupArchiveSummary {
                archive_sha256: format!("{index:064x}"),
                archive_bytes: "9007199254740993".into(),
                registered_at: "2026-12-27T00:00:00.000000Z".into(),
                format_version: 3, postgres_major: 16, module_count: 70, object_count: 0
            }).collect();
            let navigation = GridCursorPagination { on_previous: None, on_next: Some(Callback::new(|()| {})) };
            let html = view! { <ArchiveGrid records=records navigation=navigation locale=Some("ru".to_owned()) on_review=Callback::new(|_: String| {}) /> }.to_html();
            assert_eq!(html.matches("9007199254740993").count(), 25);
            assert!(html.contains("Размер (байт)"));
            assert!(html.contains("Модули"));
            assert!(html.contains("2026-12-27T00:00:00.000000Z"));
            let empty = view! { <ArchiveGrid records=vec![] navigation=navigation locale=Some("ru".to_owned()) on_review=Callback::new(|_: String| {}) /> }.to_html();
            assert!(empty.contains("Нет зарегистрированных резервных копий."));
            let review = super::super::restore_review::review_grid(vec![
                rustok_backup_ports::BackupRestoreModuleReview {
                    slug: "business_plus".into(),
                    source_always_on: Some(false),
                    source_default_enabled: Some(true),
                    source_declared_version: Some("0.1.0".into()),
                    source_registry_version: None,
                    target_always_on: None,
                    target_registry_version: None,
                    version_relation: rustok_backup_ports::BackupRestoreVersionRelation::NotComparable,
                },
            ], Some("ru".to_owned())).to_html();
            assert!(review.contains("business_plus"));
            assert!(review.contains("Отсутствует необязательный модуль"));
        });
        owner.cleanup();
    }
}
