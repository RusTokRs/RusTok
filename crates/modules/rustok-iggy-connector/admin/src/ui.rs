use leptos::prelude::*;
use leptos::task::spawn_local;
use rustok_auth_ui::ui::leptos::hooks::{use_tenant, use_token};
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::Button;

use crate::core::{
    BundledState, CONNECTOR_MODES, ConnectorEdits, ExternalFields, bundled_form, bundled_state,
    can_enable_bundled, is_known_mode, readiness_key, save_outcome_key,
};
use crate::model::IggyConnectorForm;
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

fn backend_addresses(current: &crate::model::IggyConnectorConfiguration) -> String {
    current.external_addresses.join("\n")
}

fn backend_mode(current: &crate::model::IggyConnectorConfiguration) -> String {
    if is_known_mode(&current.desired_mode) {
        current.desired_mode.clone()
    } else {
        "bundled".to_string()
    }
}

/// A `deployment` resolver is owned by the deployment, not the operator: the form has always shown
/// the resolver menu's `env` value and an empty secret key for it, and still saves that back.
fn backend_password_resolver(current: &crate::model::IggyConnectorConfiguration) -> String {
    if current.password_resolver == "deployment" {
        "env".to_string()
    } else {
        current.password_resolver.clone()
    }
}

fn backend_password_key(current: &crate::model::IggyConnectorConfiguration) -> String {
    if current.password_resolver == "deployment" {
        String::new()
    } else {
        current.password_key.clone()
    }
}

#[component]
pub fn IggyConnectorAdmin() -> impl IntoView {
    view! { <IggyConnectorSettings standalone=true /> }
}

#[component]
pub fn IggyConnectorSettings(
    #[prop(optional)] standalone: bool,
    #[prop(optional)] on_readiness: Option<Callback<bool>>,
    #[prop(optional)] on_saved: Option<Callback<()>>,
) -> impl IntoView {
    let locale = use_context::<UiRouteContext>()
        .and_then(|context| context.locale)
        .unwrap_or_else(|| "en".to_string());
    let locale = StoredValue::new(locale);
    let t = move |key: &str| locale.with_value(|locale| crate::i18n::t(Some(locale), key, key));
    let token = use_token();
    let tenant = use_tenant();
    let configuration = loaded_resource(
        move || (token.get(), tenant.get()),
        move |(token, tenant)| async move { transport::fetch_configuration(token, tenant).await },
    );

    // The form is the resolved configuration with the operator's edits laid over it, not a set of
    // cells an `Effect` fills after the first render. An `Effect` is not driven before the server
    // produces the response, so a form built that way arrives empty.
    let (edits, set_edits) = signal(ConnectorEdits::default());
    let (saving, set_saving) = signal(false);
    let (save_result, set_save_result) = signal(Option::<Result<String, String>>::None);

    let resolved = move || configuration.get().and_then(Result::ok);
    if let Some(on_readiness) = on_readiness {
        Effect::new(move |_| {
            let ready = !saving.get()
                && resolved().is_some_and(|current| edits.get().is_ready_for_profile(&current));
            on_readiness.run(ready);
        });
    }
    let field =
        move |read: fn(&ConnectorEdits) -> Option<String>,
              extract: fn(&crate::model::IggyConnectorConfiguration) -> String| {
            let edited = edits.get();
            read(&edited)
                .or_else(|| resolved().map(|current| extract(&current)))
                .unwrap_or_default()
        };

    let mode = Signal::derive(move || {
        let edited = edits.get();
        edited
            .mode
            .clone()
            .or_else(|| resolved().map(|current| backend_mode(&current)))
            .unwrap_or_else(|| "bundled".to_string())
    });
    let addresses =
        Signal::derive(move || field(|edits| edits.addresses.clone(), backend_addresses));
    let username = Signal::derive(move || {
        field(
            |edits| edits.username.clone(),
            |current| current.external_username.clone(),
        )
    });
    let password_resolver = Signal::derive(move || {
        let val = field(
            |edits| edits.password_resolver.clone(),
            backend_password_resolver,
        );
        if val.is_empty() {
            "env".to_string()
        } else {
            val
        }
    });
    let password_key =
        Signal::derive(move || field(|edits| edits.password_key.clone(), backend_password_key));
    let tls_enabled = Signal::derive(move || {
        let edited = edits.get();
        edited
            .tls_enabled
            .or_else(|| resolved().map(|current| current.tls_enabled))
            .unwrap_or(false)
    });
    let tls_domain = Signal::derive(move || {
        field(
            |edits| edits.tls_domain.clone(),
            |current| current.tls_domain.clone().unwrap_or_default(),
        )
    });

    let submit = move |input: IggyConnectorForm| {
        if saving.get_untracked() {
            return;
        }
        let requested_mode = input.mode.clone();
        let token = token.get();
        let tenant = tenant.get();
        let active_mode = resolved()
            .map(|current| current.active_mode)
            .unwrap_or_default();
        set_saving.set(true);
        set_save_result.set(None);
        spawn_local(async move {
            let result = transport::update_configuration(token, tenant, input)
                .await
                .map(|outcome| {
                    configuration.refetch();
                    set_edits.update(|edits| edits.mark_saved(&requested_mode));
                    if let Some(on_saved) = on_saved {
                        on_saved.run(());
                    }
                    t(save_outcome_key(&active_mode, &outcome))
                })
                .map_err(|error| error.to_string());
            set_save_result.set(Some(result));
            set_saving.set(false);
        });
    };
    let save_external = move || {
        submit(
            ExternalFields {
                addresses: addresses.get(),
                username: username.get(),
                password_resolver: password_resolver.get(),
                password_key: password_key.get(),
                tls_enabled: tls_enabled.get(),
                tls_domain: tls_domain.get(),
            }
            .into_form(),
        );
    };
    let enable_bundled = move || submit(bundled_form());

    view! {
        <section class=if standalone { "flex flex-1 flex-col gap-6 p-4 md:px-6" } else { "flex flex-col gap-6" }>
            {standalone.then(|| view! {
                <header class="rounded-xl border border-border bg-card p-6 shadow-sm">
                    <h1 class="text-2xl font-semibold text-card-foreground">{t("iggy-title")}</h1>
                    <p class="mt-2 max-w-3xl text-sm text-muted-foreground">{t("iggy-subtitle")}</p>
                </header>
            })}

            <Suspense fallback=move || view! { <div class="h-48 animate-pulse rounded-xl bg-muted"></div> }>
                {move || configuration.get().map(|result| match result {
                    Ok(current) => {
                        let local = bundled_state(&current);
                        let can_enable_local = can_enable_bundled(&current, local);
                        let readiness = t(readiness_key(&current));
                        view! {
                            <div class="space-y-5 rounded-xl border border-border bg-card p-6 shadow-sm">
                                <h2 class="text-base font-semibold text-card-foreground">{t("iggy-connection-mode")}</h2>
                                <div class="grid gap-3 md:grid-cols-2">
                                    {CONNECTOR_MODES.into_iter().map(|value| {
                                        view! {
                                            <button
                                                type="button"
                                                disabled=move || saving.get()
                                                aria-pressed=move || mode.get() == value
                                                class=move || if mode.get() == value {
                                                    "rounded-xl border border-primary bg-primary/5 p-4 text-left disabled:cursor-not-allowed disabled:opacity-50"
                                                } else {
                                                    "rounded-xl border border-border bg-background p-4 text-left hover:border-primary/50 disabled:cursor-not-allowed disabled:opacity-50"
                                                }
                                                on:click=move |_| {
                                                    set_edits.update(|edits| {
                                                        edits.mode = Some(value.to_string());
                                                    });
                                                    set_save_result.set(None);
                                                }
                                            >
                                                <span class="block font-semibold text-card-foreground">{t(&format!("iggy-mode-{value}"))}</span>
                                            </button>
                                        }
                                    }).collect_view()}
                                </div>

                                <dl class="grid gap-2 text-sm sm:grid-cols-2 lg:max-w-2xl">
                                    <dt class="text-muted-foreground">{t("iggy-active-mode")}</dt>
                                    <dd class="font-mono">{current.active_mode}</dd>
                                    <dt class="text-muted-foreground">{t("iggy-desired-mode")}</dt>
                                    <dd class="font-mono">{current.desired_mode}</dd>
                                    <dt class="text-muted-foreground">{t("iggy-status")}</dt>
                                    <dd>{readiness}</dd>
                                </dl>

                                {current.configuration_error.map(|error| view! {
                                    <div class="rounded-lg border border-amber-500/30 bg-amber-500/10 p-3 text-sm text-amber-800">
                                        {error}
                                    </div>
                                })}
                            </div>
                            <Show when=move || mode.get() == "bundled">
                                <div class="space-y-3 rounded-xl border border-border bg-card p-6">
                                    <p role="status">{t(local.label_key())}</p>
                                    {(local == BundledState::Missing).then(|| view! {
                                        <details>
                                            <summary>{t("iggy-install")}</summary>
                                            <p>{t("iggy-install-help")}</p>
                                        </details>
                                    })}
                                    {can_enable_local.then(|| view! {
                                        <Button loading=move || saving.get() on_click=Box::new(enable_bundled)>
                                            {t("iggy-enable")}
                                        </Button>
                                    })}
                                </div>
                            </Show>
                        }.into_any()
                    },
                    Err(error) => view! {
                        <div class="rounded-xl border border-destructive/30 bg-destructive/10 p-4 text-sm text-destructive">
                            {error.to_string()}
                        </div>
                    }.into_any(),
                })}
            </Suspense>

            <Show when=move || mode.get() == "external">
                <fieldset
                    class="grid gap-5 rounded-xl border border-border bg-card p-6 shadow-sm md:grid-cols-2"
                    disabled=move || saving.get()
                >
                    <label class="space-y-2 md:col-span-2">
                        <span class="text-sm font-medium">{t("iggy-addresses")}</span>
                        <textarea
                            class="min-h-24 w-full rounded-lg border border-input bg-background px-3 py-2 font-mono text-sm"
                            placeholder="iggy.example.com:8090"
                            prop:value=move || addresses.get()
                            on:input=move |event| set_edits.update(|edits| edits.addresses = Some(event_target_value(&event)))
                        />
                        <span class="block text-xs text-muted-foreground">{t("iggy-addresses-help")}</span>
                    </label>
                    <label class="space-y-2">
                        <span class="text-sm font-medium">{t("iggy-username")}</span>
                        <input
                            class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm"
                            prop:value=move || username.get()
                            on:input=move |event| set_edits.update(|edits| edits.username = Some(event_target_value(&event)))
                        />
                    </label>
                    <label class="space-y-2">
                        <span class="text-sm font-medium">{t("iggy-resolver")}</span>
                        <select
                            class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm"
                            prop:value=move || password_resolver.get()
                            on:change=move |event| set_edits.update(|edits| edits.password_resolver = Some(event_target_value(&event)))
                        >
                            <option value="env">{t("iggy-resolver-env")}</option>
                            <option value="mounted_file">{t("iggy-resolver-file")}</option>
                        </select>
                    </label>
                    <label class="space-y-2 md:col-span-2">
                        <span class="text-sm font-medium">{t("iggy-password-key")}</span>
                        <input
                            class="w-full rounded-lg border border-input bg-background px-3 py-2 font-mono text-sm"
                            placeholder="RUSTOK_IGGY_PASSWORD"
                            prop:value=move || password_key.get()
                            on:input=move |event| set_edits.update(|edits| edits.password_key = Some(event_target_value(&event)))
                        />
                        <span class="block text-xs text-muted-foreground">
                            {t("iggy-password-key-help")}
                        </span>
                    </label>
                    <label class="flex items-center gap-3">
                        <input
                            type="checkbox"
                            prop:checked=move || tls_enabled.get()
                            on:change=move |event| set_edits.update(|edits| edits.tls_enabled = Some(event_target_checked(&event)))
                        />
                        <span class="text-sm font-medium">{t("iggy-tls")}</span>
                    </label>
                    <Show when=move || tls_enabled.get()>
                        <label class="space-y-2">
                            <span class="text-sm font-medium">{t("iggy-tls-domain")}</span>
                            <input
                                class="w-full rounded-lg border border-input bg-background px-3 py-2 text-sm"
                                prop:value=move || tls_domain.get()
                                on:input=move |event| set_edits.update(|edits| edits.tls_domain = Some(event_target_value(&event)))
                            />
                        </label>
                    </Show>
                </fieldset>
            </Show>

            <div class="flex flex-wrap items-center gap-4">
                <Show when=move || mode.get() == "external">
                    <Button loading=move || saving.get() on_click=Box::new(save_external)>
                        {t("iggy-check-and-save")}
                    </Button>
                </Show>
                {move || save_result.get().map(|result| match result {
                    Ok(message) => view! { <span class="text-sm text-emerald-600">{message}</span> }.into_any(),
                    Err(error) => view! { <span class="text-sm text-destructive">{error}</span> }.into_any(),
                })}
            </div>
        </section>
    }
}
