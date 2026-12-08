use leptos::prelude::*;
use leptos::task::spawn_local;
use rustok_auth_ui::ui::leptos::hooks::{use_tenant, use_token};

use rustok_iggy_connector_admin::{IggyConnectorAdmin, IggyConnectorSettings};
use rustok_ui_core::UiRouteContext;

use crate::core::{
    EventDeliverySummaryViewModel, EventsAdminLabels, KNOWN_PROFILES, PROFILE_IGGY, PROFILE_OUTBOX,
    can_save_profile,
};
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
pub fn EventsAdmin() -> impl IntoView {
    let route = use_context::<UiRouteContext>().unwrap_or_default();
    if route.subpath_matches("connector") {
        view! { <IggyConnectorAdmin /> }.into_any()
    } else {
        view! { <EventsDeliveryAdmin /> }.into_any()
    }
}

#[component]
fn EventsDeliveryAdmin() -> impl IntoView {
    let token = use_token();
    let tenant = use_tenant();
    let configuration = loaded_resource(
        move || (token.get(), tenant.get()),
        move |(token, tenant)| async move { transport::fetch_configuration(token, tenant).await },
    );
    // The operator's choice is an edit laid over the resolved configuration, not a signal an
    // `Effect` copies it into: an `Effect` is not driven before the response, so the form would be
    // served showing a profile nobody selected. The profile shown is the edit when there is one and
    // the backend's desired profile otherwise.
    let (profile_edit, set_profile_edit) = signal(Option::<String>::None);
    let (saving, set_saving) = signal(false);
    let (save_result, set_save_result) = signal(Option::<Result<String, String>>::None);
    let (iggy_ready, set_iggy_ready) = signal(false);

    let locale = use_context::<UiRouteContext>().and_then(|context| context.locale);
    let labels = EventsAdminLabels::resolve(locale.as_deref());

    let selected_profile = Signal::derive(move || {
        if let Some(edited) = profile_edit.get() {
            return edited;
        }
        configuration
            .get()
            .and_then(Result::ok)
            .map(|configuration| configuration.desired_profile)
            .unwrap_or_else(|| String::from(PROFILE_OUTBOX))
    });

    let select_profile = move |profile: String| {
        if profile != selected_profile.get_untracked() {
            set_iggy_ready.set(false);
            set_profile_edit.set(Some(profile));
            set_save_result.set(None);
        }
    };

    let can_save = move || {
        !saving.get()
            && configuration
                .get()
                .and_then(Result::ok)
                .is_some_and(|current| {
                    can_save_profile(&selected_profile.get(), &current, iggy_ready.get())
                })
    };

    let labels_save = labels.clone();
    let save = move |_| {
        if !can_save() {
            return;
        }
        let token = token.get();
        let tenant = tenant.get();
        let profile = selected_profile.get();
        let labels_save = labels_save.clone();
        set_saving.set(true);
        set_save_result.set(None);
        spawn_local(async move {
            let result = transport::update_profile(token, tenant, profile)
                .await
                .map(|outcome| {
                    labels_save
                        .format_save_outcome(outcome.restart_required)
                        .to_string()
                })
                .map_err(|error| error.to_string());
            if result.is_ok() {
                configuration.refetch();
            }
            set_save_result.set(Some(result));
            set_saving.set(false);
        });
    };

    let labels_view = labels.clone();
    let iggy_configuration_required = StoredValue::new(labels.iggy_configuration_required.clone());

    view! {
        <section class="flex flex-1 flex-col gap-6 p-4 md:px-6">
            <header class="rounded-xl border border-border bg-card p-6 shadow-sm">
                <h1 class="text-2xl font-semibold text-card-foreground">{labels.title.clone()}</h1>
                <p class="mt-2 max-w-3xl text-sm text-muted-foreground">
                    {labels.subtitle.clone()}
                </p>
            </header>

            <Suspense fallback=move || view! { <div class="h-48 animate-pulse rounded-xl bg-muted"></div> }>
                {
                    let labels_view = labels_view.clone();
                    move || {
                        let labels_view = labels_view.clone();
                        configuration.get().map(move |result| match result {
                            Ok(current) => {
                                let summary = EventDeliverySummaryViewModel::from_configuration(&current, &labels_view);
                                let journal_ready = current.iggy_journal_ready;
                                let iggy_active = current.active_profile == PROFILE_IGGY;
                                let journal_required = labels_view.iggy_journal_required.clone();
                                let reverse_cutover_required = labels_view.reverse_cutover_required.clone();
                                view! {
                                    <div class="space-y-5 rounded-xl border border-border bg-card p-6 shadow-sm">
                                        <div class="grid gap-3 lg:grid-cols-2">
                                            {KNOWN_PROFILES
                                                .into_iter()
                                                .map(|value| {
                                                    let label = labels_view.profile_label(value).to_string();
                                                    let description = labels_view.profile_description(value).to_string();
                                                    view! {
                                                        <button
                                                            type="button"
                                                            disabled=move || saving.get()
                                                            aria-pressed=move || selected_profile.get() == value
                                                            class=move || {
                                                                if selected_profile.get() == value {
                                                                    "rounded-xl border border-primary bg-primary/5 p-4 text-left"
                                                                } else {
                                                                    "rounded-xl border border-border bg-background p-4 text-left hover:border-primary/50"
                                                                }
                                                            }
                                                            on:click=move |_| select_profile(value.to_string())
                                                        >
                                                            <span class="block font-semibold text-card-foreground">{label}</span>
                                                            <span class="mt-1 block text-sm text-muted-foreground">{description}</span>
                                                        </button>
                                                    }
                                                })
                                                .collect_view()}
                                        </div>
                                        <Show when=move || selected_profile.get() == PROFILE_IGGY && !journal_ready>
                                            <p class="text-sm text-muted-foreground">{journal_required.clone()}</p>
                                        </Show>
                                        <Show when=move || selected_profile.get() == PROFILE_OUTBOX && iggy_active>
                                            <p class="text-sm text-muted-foreground">{reverse_cutover_required.clone()}</p>
                                        </Show>
                                        <dl class="grid gap-2 text-sm sm:grid-cols-2 lg:max-w-2xl">
                                            <dt class="text-muted-foreground">{labels_view.active_profile.clone()}</dt>
                                            <dd class="font-mono">{summary.active_profile}</dd>
                                            <dt class="text-muted-foreground">{labels_view.active_route.clone()}</dt>
                                            <dd>{summary.route_status}</dd>
                                            <dt class="text-muted-foreground">{labels_view.desired_profile.clone()}</dt>
                                            <dd class="font-mono">{summary.desired_profile}</dd>
                                            <dt class="text-muted-foreground">{labels_view.iggy_connector.clone()}</dt>
                                            <dd>{summary.connector_status}</dd>
                                        </dl>
                                    </div>
                                }
                                .into_any()
                            }
                            Err(error) => view! {
                                <div class="rounded-xl border border-destructive/30 bg-destructive/10 p-4 text-sm text-destructive">
                                    {error.to_string()}
                                </div>
                            }
                            .into_any(),
                        })
                    }
                }
            </Suspense>

            <Show when=move || selected_profile.get() == PROFILE_IGGY>
                <IggyConnectorSettings
                    on_readiness=Callback::new(move |ready| set_iggy_ready.set(ready))
                    on_saved=Callback::new(move |()| configuration.refetch())
                />
                <Show when=move || !iggy_ready.get()>
                    <p class="text-sm text-muted-foreground">{iggy_configuration_required.get_value()}</p>
                </Show>
            </Show>

            <div class="flex flex-wrap items-center gap-4">
                <button
                    type="button"
                    class="rounded-lg bg-primary px-4 py-2 text-sm font-medium text-primary-foreground disabled:opacity-50"
                    disabled=move || !can_save()
                    on:click=save
                >
                    {
                        let labels_btn = labels.clone();
                        move || if saving.get() { labels_btn.saving.clone() } else { labels_btn.save_profile.clone() }
                    }
                </button>
                {move || {
                    save_result.get().map(|result| match result {
                        Ok(message) => view! { <span class="text-sm text-emerald-600">{message}</span> }.into_any(),
                        Err(error) => view! { <span class="text-sm text-destructive">{error}</span> }.into_any(),
                    })
                }}
            </div>

        </section>
    }
}
