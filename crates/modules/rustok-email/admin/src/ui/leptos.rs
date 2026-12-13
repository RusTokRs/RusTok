use leptos::prelude::*;
use leptos::task::spawn_local;
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_current_user, use_tenant, use_token};
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{Button, Input};
use rustok_ui_transport::UiTransportPath;

use crate::core::{EmailEdits, EmailField};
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
                        Ok(initial) => view! { <EmailSettingsForm path=path scope=scope initial=initial /> }.into_any(),
                        Err(_) => view! { <p role="alert">{t(locale.as_deref(), "email.loadError", "Email settings are unavailable.")}</p> }.into_any(),
                    })
                }}
            </Suspense>
        </section>
    }
}

#[component]
fn EmailSettingsForm(
    path: UiTransportPath,
    scope: RequestScope,
    initial: SettingsSnapshot,
) -> impl IntoView {
    let (read, set_read) = signal(initial);
    let (edits, set_edits) = signal(EmailEdits::default());
    let (saving, set_saving) = signal(false);
    let (status, set_status) = signal(None::<Result<(), &'static str>>);
    let scope = StoredValue::new(scope);
    let locale = scope.with_value(|scope| scope.locale.clone());
    let submit = move || {
        if saving.get_untracked() {
            return;
        }
        let snapshot = read.get_untracked();
        let document = serde_json::from_str(&snapshot.settings)
            .map_err(|_| "email.error")
            .and_then(|base| edits.get_untracked().apply(&base));
        let document = match document {
            Ok(document) => document,
            Err(key) => {
                set_status.set(Some(Err(key)));
                return;
            }
        };
        set_saving.set(true);
        set_status.set(None);
        spawn_local(async move {
            let result = transport::write(
                path,
                scope.get_value(),
                document.to_string(),
                snapshot.schema_version,
            )
            .await;
            match result {
                Ok(snapshot) => {
                    set_read.set(snapshot);
                    set_edits.set(EmailEdits::default());
                    set_status.set(Some(Ok(())));
                }
                Err(_) => set_status.set(Some(Err("email.error"))),
            }
            set_saving.set(false);
        });
    };
    let fields = [
        (EmailField::Host, "email.smtp.host", "SMTP Host"),
        (EmailField::Port, "email.smtp.port", "SMTP Port"),
        (EmailField::Username, "email.smtp.username", "SMTP Username"),
        (EmailField::From, "email.smtp.fromAddress", "From Address"),
    ];
    let form_locale = locale.clone();
    let save_label = t(locale.as_deref(), "email.save", "Save Settings");

    view! {
        <section class="max-w-xl space-y-4 rounded-xl border border-border bg-card p-6">
            <p role="status">{t(locale.as_deref(), "email.deploymentNotice", "Saved tenant settings are not applied to the active SMTP transport. Configure SMTP credentials through the deployment configuration.")}</p>
            {fields.into_iter().map(|(field, key, fallback)| {
                let label = t(form_locale.as_deref(), key, fallback);
                let value = Signal::derive(move || {
                    edits.get().get(field).map(str::to_owned).unwrap_or_else(|| {
                        serde_json::from_str(&read.get().settings)
                            .map(|settings| field.display(&settings))
                            .unwrap_or_default()
                    })
                });
                view! {
                    <label class="block space-y-1">
                        <span>{label}</span>
                        <Input
                            derived_value=value
                            render_value=true
                            set_value=SignalSetter::map(move |value: String| set_edits.update(|edits| edits.set(field, value)))
                            disabled=saving
                        />
                    </label>
                }
            }).collect_view()}
            <Button on_click=Box::new(submit) loading=saving>{save_label}</Button>
            {move || match status.get() {
                Some(Ok(())) => view! { <p role="status">{t(locale.as_deref(), "email.saved", "Settings saved.")}</p> }.into_any(),
                Some(Err(key)) => view! { <p role="alert">{t(locale.as_deref(), key, "Unable to save email settings.")}</p> }.into_any(),
                None => ().into_any(),
            }}
        </section>
    }
}
