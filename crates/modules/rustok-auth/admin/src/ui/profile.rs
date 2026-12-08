use leptos::prelude::*;
use leptos::task::spawn_local;
use rustok_auth_ui::model::ClientAuthScope;
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_auth_ui::ui::leptos::storage::matches_request_tenant;
use rustok_ui_core::UiRouteContext;
use rustok_ui_forms::FormState;
use rustok_ui_leptos::{Input as DesignInput, Label};

use crate::core::{
    prepare_email_change_confirmation, prepare_email_change_request, prepare_profile_name,
};
use crate::i18n::{auth_transport_error_message, t};
use crate::transport::{confirm_email_change, request_email_change, update_profile};
use crate::ui::components::{Button, Input, PageHeader};

#[component]
pub fn Profile<F, IV>(language_toggle: F) -> impl IntoView
where
    F: Fn() -> IV + 'static,
    IV: IntoView + 'static,
{
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale_stored = StoredValue::new(route_context.locale);
    let t_local = move |key: &str, fallback: &str| {
        locale_stored.with_value(|l| t(l.as_deref(), key, fallback))
    };

    let auth = use_auth();
    let current_user = auth.user();
    let token = use_token();
    let tenant = use_tenant();

    let initial_email = current_user
        .get_untracked()
        .map(|user| user.email)
        .unwrap_or_default();
    let (email, set_email) = signal(initial_email);

    // Keep an explicit blank draft distinct from no edit, and never carry a draft
    // or a success notice into another provider generation.
    let scope = Signal::derive({
        let auth = auth.clone();
        move || auth.client_scope()
    });
    let draft = RwSignal::new(None::<(ClientAuthScope, String)>);
    let name = Signal::derive(move || {
        let scope = scope.get();
        if !scope.is_ready() {
            return String::new();
        }
        draft
            .get()
            .filter(|(started, _)| *started == scope)
            .map(|(_, name)| name)
            .or_else(|| current_user.get().and_then(|user| user.name))
            .unwrap_or_default()
    });
    let name_busy = RwSignal::new(false);
    let name_feedback = RwSignal::new(None::<(ClientAuthScope, FormState)>);
    let form_state = Signal::derive(move || {
        let scope = scope.get();
        name_feedback
            .get()
            .filter(|(started, _)| *started == scope)
            .map(|(_, feedback)| feedback)
            .unwrap_or_default()
    });
    let name_disabled = Signal::derive({
        let auth = auth.clone();
        move || name_busy.get() || !auth.is_authenticated()
    });

    let (new_email, set_new_email) = signal(String::new());
    let (email_change_password, set_email_change_password) = signal(String::new());
    let (email_change_token, set_email_change_token) = signal(String::new());
    let (email_change_error, set_email_change_error) = signal(Option::<String>::None);
    let (email_change_success, set_email_change_success) = signal(Option::<String>::None);
    let (email_change_busy, set_email_change_busy) = signal(false);
    let on_save = Callback::new(move |_| {
        if name_busy.try_get_untracked() != Some(false) {
            return;
        }
        let started = auth.client_scope_untracked();
        let (Some(token), Some(tenant), Some(actor)) = untrack(|| {
            (
                auth.get_token(),
                auth.get_tenant(),
                auth.user().try_get_untracked().flatten(),
            )
        }) else {
            return;
        };
        if !started.is_ready() || untrack(|| auth.is_token_expired()) {
            return;
        }
        let name_value = prepare_profile_name(name.get_untracked());
        name_busy.set(true);
        name_feedback.set(None);

        let auth = auth.clone();
        spawn_local(async move {
            if name_busy.try_get_untracked().is_none() {
                return;
            }
            if auth.client_scope_untracked() != started
                || untrack(|| auth.is_token_expired())
                || !matches_request_tenant(&tenant)
            {
                let _ = name_busy.try_update(|busy| *busy = false);
                return;
            }
            let result = update_profile(token, tenant, name_value).await;
            if name_busy.try_get_untracked().is_none() {
                return;
            }
            if auth.client_scope_untracked() != started {
                let _ = name_busy.try_update(|busy| *busy = false);
                return;
            }

            let feedback = match result {
                Ok(user)
                    if user.id == actor.id
                        && auth.accept_account_name(started, &user.id, user.name.clone()) =>
                {
                    let _ = draft.try_update(|draft| *draft = None);
                    FormState::success()
                }
                Ok(_) => FormState::with_form_error(t_local(
                    "profile.nameSaveUnconfirmed",
                    "The saved name could not be confirmed. Reload the page before trying again.",
                )),
                Err(error) => {
                    FormState::with_form_error(locale_stored.with_value(|locale| {
                        auth_transport_error_message(locale.as_deref(), &error)
                    }))
                }
            };
            let _ = name_feedback.try_update(|slot| *slot = Some((started, feedback)));
            let _ = name_busy.try_update(|busy| *busy = false);
        });
    });

    let on_request_email_change = Callback::new(move |_| {
        let (Some(token_value), Some(tenant_value)) = (token.get(), tenant.get()) else {
            set_email_change_error.set(Some(t_local(
                "errors.auth.unauthorized",
                "You are not authorized to perform this action.",
            )));
            return;
        };
        let Some(request) =
            prepare_email_change_request(new_email.get(), email_change_password.get())
        else {
            set_email_change_error.set(Some(t_local(
                "profile.emailChangeRequired",
                "Enter a new email address and your current password.",
            )));
            return;
        };

        set_email_change_busy.set(true);
        set_email_change_error.set(None);
        set_email_change_success.set(None);
        spawn_local(async move {
            let result = request_email_change(
                token_value,
                tenant_value,
                request.email,
                request.current_password,
            )
            .await;
            match result {
                Ok(()) => {
                    set_email_change_password.set(String::new());
                    set_email_change_success.set(Some(t_local(
                        "profile.emailChangeSent",
                        "A confirmation token was sent to the new email address.",
                    )));
                }
                Err(error) => {
                    let message = locale_stored.with_value(|locale| {
                        auth_transport_error_message(locale.as_deref(), &error)
                    });
                    set_email_change_error.set(Some(message));
                }
            }
            set_email_change_busy.set(false);
        });
    });

    let on_confirm_email_change = Callback::new(move |_| {
        let token_value = token.get();
        let (Some(tenant_value), Some(confirmation_token)) = (
            tenant.get(),
            prepare_email_change_confirmation(email_change_token.get()),
        ) else {
            set_email_change_error.set(Some(t_local(
                "profile.emailChangeTokenRequired",
                "Enter the confirmation token from your email.",
            )));
            return;
        };

        set_email_change_busy.set(true);
        set_email_change_error.set(None);
        set_email_change_success.set(None);
        spawn_local(async move {
            let result = confirm_email_change(token_value, tenant_value, confirmation_token).await;
            match result {
                Ok(confirmed_email) => {
                    set_email.set(confirmed_email);
                    set_new_email.set(String::new());
                    set_email_change_token.set(String::new());
                    set_email_change_password.set(String::new());
                    set_email_change_success.set(Some(t_local(
                        "profile.emailChangeConfirmed",
                        "Email address updated. Other active sessions were signed out.",
                    )));
                }
                Err(error) => {
                    let message = locale_stored.with_value(|locale| {
                        auth_transport_error_message(locale.as_deref(), &error)
                    });
                    set_email_change_error.set(Some(message));
                }
            }
            set_email_change_busy.set(false);
        });
    });

    view! {
        <section class="flex flex-1 flex-col p-4 md:px-6">
            <PageHeader
                title=t_local("profile.title", "Profile & preferences")
                subtitle=t_local("profile.subtitle", "Manage your account name, email and admin interface language.")
                eyebrow=t_local("profile.badge", "Profile")
                actions=view! {
                    <Button on_click=on_save disabled=name_disabled>{t_local("profile.save", "Save name")}</Button>
                }
                .into_any()
            />

            <div class="grid gap-6 lg:grid-cols-2">
                <div class="grid gap-4 rounded-xl border border-border bg-card p-6 shadow-sm">
                    <h3 class="text-lg font-semibold text-card-foreground">
                        {t_local("profile.sectionTitle", "Profile details")}
                    </h3>
                    <p class="text-sm text-muted-foreground">
                        {t_local("profile.sectionSubtitle", "Keep your admin identity current across tenants.")}
                    </p>
                    <div class="flex flex-col gap-2">
                        <Label r#for="account-profile-name">{t_local("profile.nameLabel", "Full name")}</Label>
                        <DesignInput
                            id="account-profile-name"
                            derived_value=name
                            set_value=SignalSetter::map(move |value| {
                                let started = scope.get_untracked();
                                if started.is_ready() && !name_disabled.get_untracked() {
                                    draft.set(Some((started, value)));
                                }
                            })
                            disabled=name_disabled
                            placeholder="Alex Morgan"
                            render_value=true
                        />
                    </div>
                    <div class="flex flex-col gap-2">
                        <label class="text-sm text-muted-foreground">
                            {t_local("profile.emailLabel", "Email")}
                        </label>
                        <p class="rounded-xl border border-input bg-muted px-4 py-3 text-sm text-muted-foreground">
                            {move || email.get()}
                        </p>
                    </div>
                    <div class="grid gap-3 rounded-xl border border-border p-4">
                        <h4 class="text-sm font-semibold text-card-foreground">
                            {t_local("profile.emailChangeTitle", "Change email address")}
                        </h4>
                        <p class="text-sm text-muted-foreground">
                            {t_local("profile.emailChangeHint", "Confirm ownership of the new mailbox. Your current address remains active until confirmation.")}
                        </p>
                        <Input
                            value=new_email
                            set_value=set_new_email
                            placeholder="name@example.com"
                            type_="email"
                            label=t_local("profile.newEmailLabel", "New email address")
                        />
                        <Input
                            value=email_change_password
                            set_value=set_email_change_password
                            placeholder="********"
                            type_="password"
                            label=t_local("profile.currentPasswordLabel", "Current password")
                        />
                        <Button
                            on_click=on_request_email_change
                            disabled=Signal::derive(move || email_change_busy.get())
                        >
                            {t_local("profile.sendEmailChangeToken", "Send confirmation token")}
                        </Button>
                        <Input
                            value=email_change_token
                            set_value=set_email_change_token
                            placeholder="64-character token"
                            label=t_local("profile.emailChangeTokenLabel", "Confirmation token")
                        />
                        <Button
                            on_click=on_confirm_email_change
                            disabled=Signal::derive(move || email_change_busy.get())
                        >
                            {t_local("profile.confirmEmailChange", "Confirm new email")}
                        </Button>
                        <Show when=move || email_change_error.get().is_some()>
                            <p class="text-sm text-destructive">
                                {move || email_change_error.get().unwrap_or_default()}
                            </p>
                        </Show>
                        <Show when=move || email_change_success.get().is_some()>
                            <p class="text-sm text-emerald-700 dark:text-emerald-400">
                                {move || email_change_success.get().unwrap_or_default()}
                            </p>
                        </Show>
                    </div>
                    <Show when=move || form_state.get().form_error.is_some()>
                        <div class="rounded-xl bg-destructive/10 border border-destructive/20 px-4 py-2 text-sm text-destructive">
                            {move || form_state.get().form_error.unwrap_or_default()}
                        </div>
                    </Show>
                    <Show when=move || form_state.get().is_success>
                        <div class="rounded-xl bg-emerald-100 border border-emerald-200 px-4 py-2 text-sm text-emerald-700 dark:bg-emerald-900/30 dark:text-emerald-400">
                            {t_local("profile.saved", "Name saved.")}
                        </div>
                    </Show>
                </div>

                <div class="grid gap-4 rounded-xl border border-border bg-card p-6 shadow-sm">
                    <h3 class="text-lg font-semibold text-card-foreground">
                        {t_local("profile.preferencesTitle", "Interface settings")}
                    </h3>
                    <div class="flex items-center justify-between gap-4 py-3">
                        <div>
                            <strong class="text-foreground">{t_local("profile.uiLocaleLabel", "Admin UI language")}</strong>
                            <p class="text-sm text-muted-foreground">
                                {t_local("profile.uiLocaleHint", "Applies to the admin control center interface.")}
                            </p>
                        </div>
                        {language_toggle()}
                    </div>
                </div>
            </div>
        </section>
    }
}
