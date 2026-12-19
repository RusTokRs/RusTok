use crate::features::dashboard::transport;
use leptos::prelude::*;
use rustok_auth_ui::model::ClientAuthScope;
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_current_user, use_tenant, use_token};
use rustok_ui_transport::UiTransportPath;

use crate::app::modules::{AdminSlot, components_for_slot};
use crate::app::providers::enabled_modules::use_enabled_modules;
use crate::shared::ui::{
    Badge, BadgeVariant, Card, CardContent, CardDescription, CardHeader, CardTitle, PageHeader,
};
use crate::use_admin_locale;
use crate::widgets::stats_card::StatsCard;

#[component]
pub fn Dashboard() -> impl IntoView {
    let i18n = use_admin_locale();
    let current_user = use_current_user();
    let token = use_token();
    let tenant = use_tenant();

    let auth = use_auth();
    let path = use_context::<UiTransportPath>();
    let stats_auth = auth.clone();
    let dashboard_stats = Resource::new(
        move || {
            let scope = stats_auth.client_scope();
            (
                token.get(),
                tenant.get(),
                scope.generation,
                scope.is_ready(),
            )
        },
        move |(token_value, tenant_value, generation, ready)| async move {
            let result = if ready
                && token_value
                    .as_deref()
                    .is_some_and(|value| !value.is_empty())
                && tenant_value
                    .as_deref()
                    .is_some_and(|value| !value.is_empty())
            {
                transport::fetch_dashboard_stats(token_value, tenant_value, path).await
            } else {
                Err("Dashboard scope unavailable".to_string())
            };
            (generation, result)
        },
    );

    let activity_auth = auth.clone();
    let recent_activity = Resource::new(
        move || {
            let scope = activity_auth.client_scope();
            (
                token.get(),
                tenant.get(),
                scope.generation,
                scope.is_ready(),
            )
        },
        move |(token_value, tenant_value, generation, ready)| async move {
            let result = if ready
                && token_value
                    .as_deref()
                    .is_some_and(|value| !value.is_empty())
                && tenant_value
                    .as_deref()
                    .is_some_and(|value| !value.is_empty())
            {
                transport::fetch_recent_activity(token_value, tenant_value, 10, path).await
            } else {
                Err("Dashboard scope unavailable".to_string())
            };
            (generation, result)
        },
    );
    let stats_render_auth = auth.clone();

    let enabled_modules = use_enabled_modules();

    let module_metrics = Signal::derive(move || {
        let enabled = enabled_modules.get();
        components_for_slot(AdminSlot::DashboardMetric, Some(&enabled))
    });

    let module_sections = Signal::derive(move || {
        let enabled = enabled_modules.get();
        components_for_slot(AdminSlot::DashboardSection, Some(&enabled))
    });

    view! {
        <section class="flex flex-1 flex-col p-4 md:px-6">
            <PageHeader
                title=move || {
                    current_user
                        .get()
                        .and_then(|user| user.name)
                        .unwrap_or_else(|| "Dashboard".to_string())
                }
                eyebrow=move || i18n.translate("app.nav.dashboard").to_string()
                subtitle=move || i18n.translate("app.dashboard.subtitle").to_string()
            />

            <div class="flex flex-1 flex-col gap-6">
            <Suspense
                fallback=move || view! {
                    <div class="grid grid-cols-1 gap-4 md:grid-cols-2 xl:grid-cols-4">
                        {(0..4)
                            .map(|_| {
                                view! { <div class="h-36 animate-pulse rounded-xl bg-muted"></div> }
                            })
                            .collect_view()}
                    </div>
                }
            >
                {move || {
                    let stats_card = match current_dashboard_result(dashboard_stats.get(), stats_render_auth.client_scope()) {
                        Some(Ok(crate::features::dashboard::model::DashboardStatsResponse { dashboard_stats: Some(stats) })) => {
                            view! {
                                <StatsCard
                                    title=i18n.translate("app.dashboard.stats.users")
                                    value=stats.total_users.to_string()
                                    icon=view! { <span class="size-5 text-center text-base leading-5">"•"</span> }.into_any()
                                    trend=format!("{:+.1}%", stats.users_change)
                                    trend_label=i18n.translate("app.dashboard.stats.vsLastMonth")
                                    trend_up={stats.users_change >= 0.0}
                                />
                            }.into_any()
                        }
                        Some(_) => view! {
                            <DashboardReadUnavailable
                                message=i18n.translate("app.dashboard.stats.unavailable")
                                retry=i18n.translate("app.dashboard.retry")
                            />
                        }.into_any(),
                        None => ().into_any(),
                    };

                    view! {
                        <div class="grid grid-cols-1 gap-4 md:grid-cols-2 xl:grid-cols-4">
                            {stats_card}
                            {move || module_metrics.get().into_iter().map(|module| (module.render)()).collect_view()}
                        </div>
                    }
                }}
            </Suspense>

            <div class="grid grid-cols-1 gap-4">
                <Card>
                    <CardHeader>
                        <CardTitle>{move || i18n.translate("app.dashboard.activity.title")}</CardTitle>
                        <CardDescription>{move || i18n.translate("app.dashboard.subtitle").to_string()}</CardDescription>
                    </CardHeader>
                    <CardContent>
                    <Suspense
                        fallback=move || view! {
                            <div class="space-y-3">
                                {(0..4)
                                    .map(|_| {
                                        view! { <div class="h-14 animate-pulse rounded-lg bg-muted"></div> }
                                    })
                                    .collect_view()}
                            </div>
                        }
                    >
                        {move || {
                            let activities = match current_dashboard_result(recent_activity.get(), auth.client_scope()) {
                                Some(Ok(response)) => response.recent_activity,
                                Some(Err(_)) => return view! {
                                    <DashboardReadUnavailable
                                        message=i18n.translate("app.dashboard.activity.unavailable")
                                        retry=i18n.translate("app.dashboard.retry")
                                    />
                                }.into_any(),
                                None => return ().into_any(),
                            };

                            if activities.is_empty() {
                                view! {
                                    <div class="rounded-lg border border-dashed p-6 text-sm text-muted-foreground">
                                        {i18n.translate("app.dashboard.activity.empty")}
                                    </div>
                                }.into_any()
                            } else {
                                view! {
                                    <div class="divide-y divide-border">
                                    {activities
                                        .into_iter()
                                        .map(|item| {
                                            let time_ago = format_time_ago(&item.timestamp);
                                            let user_name = item
                                                .user
                                                .as_ref()
                                                .and_then(|u| u.name.clone())
                                                .unwrap_or_else(|| i18n.translate("app.dashboard.activity.system").to_string());
                                            view! {
                                                <div class="flex items-start justify-between gap-4 py-3 first:pt-0 last:pb-0">
                                                    <div class="min-w-0">
                                                        <div class="flex items-center gap-2">
                                                            <Badge variant=BadgeVariant::Secondary>{item.r#type.clone()}</Badge>
                                                            <span class="truncate font-medium text-foreground">{item.description}</span>
                                                        </div>
                                                        <p class="mt-1 text-sm text-muted-foreground">
                                                            {format!("by {}", user_name)}
                                                        </p>
                                                    </div>
                                                    <span class="shrink-0 text-xs text-muted-foreground">
                                                        {time_ago}
                                                    </span>
                                                </div>
                                            }
                                        })
                                        .collect_view()}
                                    </div>
                                }.into_any()
                            }
                        }}
                    </Suspense>
                    </CardContent>
                </Card>
            </div>

            <div class="grid gap-4 lg:grid-cols-2">
                {move || module_sections.get().into_iter().map(|module| (module.render)()).collect_view()}
            </div>
            </div>

        </section>
    }
}

// A Resource retains its previous value during refetch; only the currently
// verified auth generation can render a dashboard payload.
fn current_dashboard_result<T>(
    result: Option<(u64, Result<T, String>)>,
    scope: ClientAuthScope,
) -> Option<Result<T, String>> {
    result.and_then(|(generation, result)| {
        (scope.is_ready() && generation == scope.generation).then_some(result)
    })
}

#[component]
fn DashboardReadUnavailable(message: String, retry: String) -> impl IntoView {
    // The standalone SSR shell deliberately has no hydration scripts.
    // A native document navigation retries the read in every delivery profile.
    view! {
        <div role="alert" class="rounded-lg border border-destructive/30 p-4">
            <p>{message}</p>
            <a href="" rel="external" class="mt-2 inline-block underline">{retry}</a>
        </div>
    }
}

fn format_time_ago(timestamp: &str) -> String {
    use chrono::{DateTime, Utc};

    let i18n = use_admin_locale();

    let Ok(dt) = timestamp.parse::<DateTime<Utc>>() else {
        return timestamp.to_string();
    };

    let now = Utc::now();
    let duration = now.signed_duration_since(dt);

    let minutes = duration.num_minutes();
    let hours = duration.num_hours();
    let days = duration.num_days();

    if minutes < 1 {
        i18n.translate("app.time.justNow").to_string()
    } else if minutes < 60 {
        format!("{} {}", minutes, i18n.translate("app.time.minutesAgo"))
    } else if hours < 24 {
        format!("{}{}", hours, i18n.translate("app.time.hoursAgo"))
    } else if days < 30 {
        format!("{}{}", days, i18n.translate("app.time.daysAgo"))
    } else {
        dt.format("%d.%m.%Y").to_string()
    }
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;

    #[test]
    fn dashboard_read_rejects_retired_or_unverified_scope() {
        let mut scope = ClientAuthScope::new(true);
        assert_eq!(
            current_dashboard_result(Some((0, Ok(42))), scope),
            Some(Ok(42))
        );
        scope.generation += 1;
        assert_eq!(current_dashboard_result(Some((0, Ok(42))), scope), None);
        assert_eq!(
            current_dashboard_result(Some((0, Ok(42))), ClientAuthScope::new(false)),
            None
        );
    }

    #[test]
    fn unavailable_dashboard_read_has_a_native_retry_link() {
        let owner = Owner::new();
        let html = owner.with(|| {
            view! {
                <DashboardReadUnavailable
                    message="Statistics unavailable".to_string()
                    retry="Try again".to_string()
                />
            }
            .to_html()
        });
        assert!(html.contains("role=\"alert\""));
        assert!(html.contains("Statistics unavailable"));
        assert!(html.contains("href=\"\""));
        assert!(html.contains("rel=\"external\""));
        assert!(!html.contains("<button"));
    }
}
