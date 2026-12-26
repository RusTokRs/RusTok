use leptos::prelude::*;
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{Card, CardContent, CardHeader, CardTitle};
use std::sync::Arc;

use crate::core::{CacheAdminLabels, CacheDiagnosticsViewModel};
use crate::transport;

#[component]
pub fn CacheAdmin() -> impl IntoView {
    let token = use_token();
    let tenant = use_tenant();
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let labels = Arc::new(CacheAdminLabels::resolve(route_context.locale.as_deref()));

    let auth = use_auth();
    let read_auth = auth.clone();
    let request_scope = move || {
        let scope = read_auth.client_scope();
        (
            scope.generation,
            scope.is_ready(),
            token.get(),
            tenant.get(),
        )
    };
    let deployment_scope = request_scope.clone();
    let deployment_auth = auth.clone();
    // The generation ties the views to the current authenticated scope without
    // putting the access token into either SSR resource payload.
    let deployment = Resource::new(
        deployment_scope,
        |(generation, ready, token, tenant)| async move {
            let result = if ready {
                transport::fetch_cache_deployment_status(token, tenant).await
            } else {
                Err("Cache deployment authentication required".to_owned())
            };
            (generation, ready, result)
        },
    );
    let health = Resource::new(
        request_scope,
        |(generation, ready, token, tenant)| async move {
            let result = if ready {
                transport::fetch_cache_health(token, tenant).await
            } else {
                Err("Cache diagnostics authentication required".to_owned())
            };
            (generation, ready, result)
        },
    );
    let deployment_title = labels.deployment_title.clone();
    let health_title = labels.health_title.clone();
    let deployment_labels = Arc::clone(&labels);
    let health_labels = Arc::clone(&labels);

    view! {
        <div class="space-y-6">
            <header>
                <h1 class="text-2xl font-bold tracking-tight">{labels.title.clone()}</h1>
                <p class="mt-1 text-sm text-muted-foreground">{labels.subtitle.clone()}</p>
            </header>
            <div class="grid gap-4 md:grid-cols-2">
                <Card>
                    <CardHeader><CardTitle>{deployment_title.clone()}</CardTitle></CardHeader>
                    <CardContent>
                        {move || {
                            let scope = deployment_auth.client_scope();
                            let result = deployment.get().filter(|(generation, ready, _)| {
                                *generation == scope.generation && *ready == scope.is_ready()
                            }).map(|(_, _, result)| result);
                            match result {
                            None => view! { <p role="status">{deployment_labels.loading.clone()}</p> }.into_any(),
                            Some(Err(_)) => view! {
                                <p role="alert" class="text-destructive">{deployment_labels.deployment_unavailable.clone()}</p>
                            }.into_any(),
                            Some(Ok(status)) => view! {
                                <dl class="grid grid-cols-[1fr_auto] gap-x-4 gap-y-2 text-sm">
                                    <dt>{deployment_labels.deployment_backend.clone()}</dt>
                                    <dd>{deployment_labels.backend_label(status.backend).to_owned()}</dd>
                                    <dt>{deployment_labels.deployment_source.clone()}</dt>
                                    <dd>{deployment_labels.source_label(status.source).to_owned()}</dd>
                                    <dt>{deployment_labels.restart_required.clone()}</dt>
                                    <dd>{if status.restart_required { deployment_labels.yes.clone() } else { deployment_labels.no.clone() }}</dd>
                                </dl>
                            }.into_any(),
                            }
                        }}
                    </CardContent>
                </Card>
                <Card>
                    <CardHeader><CardTitle>{health_title.clone()}</CardTitle></CardHeader>
                    <CardContent>
                        {move || {
                            let scope = auth.client_scope();
                            let result = health.get().filter(|(generation, ready, _)| {
                                *generation == scope.generation && *ready == scope.is_ready()
                            }).map(|(_, _, result)| result);
                            match result {
                            None => view! { <p role="status">{health_labels.loading.clone()}</p> }.into_any(),
                            Some(Err(_)) => view! {
                                <p role="alert" class="text-destructive">{health_labels.health_unavailable.clone()}</p>
                            }.into_any(),
                            Some(Ok(response)) => {
                                let report = CacheDiagnosticsViewModel::from_payload(&response.cache_health);
                                let error_label = health_labels.health_error.clone();
                                view! {
                                    <dl class="grid grid-cols-[1fr_auto] gap-x-4 gap-y-2 text-sm">
                                        <dt>{health_labels.health_backend.clone()}</dt>
                                        <dd>{report.backend_name}</dd>
                                        <dt>{health_labels.health_configured.clone()}</dt>
                                        <dd>{if report.is_redis_configured { health_labels.yes.clone() } else { health_labels.no.clone() }}</dd>
                                        <dt>{health_labels.health_healthy.clone()}</dt>
                                        <dd>{if report.is_redis_healthy { health_labels.yes.clone() } else if report.is_redis_configured { health_labels.no.clone() } else { "—".to_owned() }}</dd>
                                        {report.error_message.map(|error| view! {
                                            <dt>{error_label}</dt>
                                            <dd class="break-all text-destructive">{error}</dd>
                                        })}
                                    </dl>
                                }.into_any()
                            }
                            }
                        }}
                    </CardContent>
                </Card>
            </div>
        </div>
    }
}
