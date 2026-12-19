use leptos::prelude::*;
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_current_user, use_tenant, use_token};
use rustok_ui_core::UiRouteContext;
use rustok_ui_transport::UiTransportPath;

use crate::core::EmailSettings;
use crate::i18n::t;
use crate::model::SettingsSnapshot;
use crate::transport::{self, RequestScope};

#[component]
pub fn EmailAdmin() -> impl IntoView {
    let context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale = context.locale;
    let request_locale = locale.clone();
    let token = use_token();
    let tenant = use_tenant();
    let actor = use_current_user();
    let path = transport::selected_path(use_context::<UiTransportPath>());
    let auth = use_auth();
    let source_auth = auth.clone();
    let settings = Resource::new(
        move || {
            let stamp = source_auth.client_scope();
            (
                stamp.generation,
                stamp.is_ready(),
                RequestScope {
                    actor: actor.get().map(|user| user.id),
                    token: token.get(),
                    tenant: tenant.get(),
                    locale: request_locale.clone(),
                },
            )
        },
        move |(generation, ready, scope)| async move {
            let tenant = scope.tenant.clone();
            let actor = scope.actor.clone();
            let result = if ready {
                transport::read(path, scope).await
            } else {
                Err("Email admin authentication required".into())
            };
            (generation, tenant, actor, result)
        },
    );
    let title = t(locale.as_deref(), "email.title", "Email Settings");

    view! {
        <section class="flex flex-1 flex-col gap-5 p-4 md:px-6">
            <h1 class="text-3xl font-bold tracking-tight">{title}</h1>
            <Suspense fallback=|| view! { <p role="status" aria-busy="true">"…"</p> }>
                {move || {
                    let scope = RequestScope { actor: actor.get().map(|user| user.id), token: token.get(), tenant: tenant.get(), locale: locale.clone() };
                    let stamp = auth.client_scope();
                    settings.get().filter(|(generation, tenant, actor, _)| {
                        stamp.is_ready() && *generation == stamp.generation && tenant == &scope.tenant && actor == &scope.actor
                    }).map(|(_, _, _, result)| match result {
                        Ok(initial) => view! { <EmailSettingsPanel initial=initial locale=locale.clone() /> }.into_any(),
                        Err(_) => view! { <p role="alert">{t(locale.as_deref(), "email.loadError", "Email settings are unavailable.")}</p> }.into_any(),
                    })
                }}
            </Suspense>
        </section>
    }
}

#[component]
fn EmailSettingsPanel(initial: SettingsSnapshot, locale: Option<String>) -> impl IntoView {
    let settings = match EmailSettings::parse(&initial.settings) {
        Ok(settings) => settings,
        Err(key) => return view! { <p role="alert">{t(locale.as_deref(), key, "Email settings are unavailable.")}</p> }.into_any(),
    };
    let enabled = if settings.enabled && settings.provider == "smtp" {
        t(locale.as_deref(), "email.stateEnabled", "Enabled")
    } else {
        t(locale.as_deref(), "email.stateDisabled", "Disabled")
    };
    let fields = [
        ("email.general.enabled", "Email delivery", enabled),
        ("email.provider", "Provider", settings.provider),
        ("email.general.from", "From address", settings.from),
        (
            "email.general.resetBaseUrl",
            "Password reset base URL",
            settings
                .reset_base_url
                .unwrap_or_else(|| t(locale.as_deref(), "email.notAvailable", "Unavailable")),
        ),
        ("email.smtp.host", "SMTP Host", settings.smtp.host),
        (
            "email.smtp.port",
            "SMTP Port",
            settings.smtp.port.to_string(),
        ),
        (
            "email.smtp.username",
            "SMTP Username",
            settings.smtp.username,
        ),
    ];
    view! {
        <section class="max-w-xl space-y-4 rounded-xl border border-border bg-card p-6">
            <p role="status">{t(locale.as_deref(), "email.deploymentNotice", "Active deployment configuration. Change it in deployment settings and restart the server.")}</p>
            <dl class="space-y-3">
                {fields.into_iter().map(|(key, fallback, value)| {
                    let label = t(locale.as_deref(), key, fallback);
                    view! { <div><dt class="font-medium">{label}</dt><dd class="break-all">{value}</dd></div> }
                }).collect_view()}
            </dl>
        </section>
    }.into_any()
}
