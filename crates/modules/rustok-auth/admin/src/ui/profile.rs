use leptos::prelude::*;
use leptos::task::spawn_local;
use rustok_auth_ui::model::ClientAuthScope;
use rustok_auth_ui::ui::leptos::storage::matches_request_tenant;
use rustok_auth_ui::ui::leptos::{AuthContext, use_auth};
use rustok_forms_leptos::{FormField, FormInput, FormLabel};
use rustok_ui_core::UiRouteContext;
use rustok_ui_forms::FormState;
use rustok_ui_leptos::{Input as DesignInput, Label};

use crate::core::{
    prepare_email_change_confirmation, prepare_email_change_request, prepare_profile_name,
};
use crate::i18n::{auth_transport_error_message, t};
use crate::transport::{confirm_email_change, request_email_change, update_profile};
use crate::ui::components::{Button, PageHeader};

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
                            {move || scope.get().is_ready().then(|| current_user.get()).flatten().map(|user| user.email).unwrap_or_default()}
                        </p>
                    </div>
                    <For
                        each=move || {
                            let active = scope.get();
                            active.is_ready().then_some(active).into_iter()
                        }
                        key=|active| active.generation
                        children=move |active| view! {
                            <EmailChangeForm active locale_stored />
                        }
                    />
                    <Show when=move || form_state.get().form_error.is_some()>
                        <div role="alert" class="rounded-xl bg-destructive/10 border border-destructive/20 px-4 py-2 text-sm text-destructive">
                            {move || form_state.get().form_error.unwrap_or_default()}
                        </div>
                    </Show>
                    <Show when=move || form_state.get().is_success>
                        <div role="status" class="rounded-xl bg-emerald-100 border border-emerald-200 px-4 py-2 text-sm text-emerald-700 dark:bg-emerald-900/30 dark:text-emerald-400">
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

fn email_change_credentials(
    auth: &AuthContext,
    active: ClientAuthScope,
) -> Option<(String, String, String)> {
    if !active.is_ready()
        || auth.client_scope_untracked() != active
        || untrack(|| auth.is_token_expired())
    {
        return None;
    }
    let (token, tenant) = untrack(|| (auth.get_token(), auth.get_tenant()));
    let tenant = tenant.filter(|tenant| matches_request_tenant(tenant))?;
    let user = auth.user().try_get_untracked().flatten()?;
    Some((token?, tenant, user.id))
}

#[component]
fn EmailChangeForm(
    active: ClientAuthScope,
    locale_stored: StoredValue<Option<String>>,
) -> impl IntoView {
    let t_local = move |key: &str, fallback: &str| {
        locale_stored.with_value(|l| t(l.as_deref(), key, fallback))
    };
    let auth = use_auth();
    let (new_email, set_new_email) = signal(String::new());
    let (password, set_password) = signal(String::new());
    let (confirmation, set_confirmation) = signal(String::new());
    let busy = RwSignal::new(false);
    let reconciliation_required = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let notice = RwSignal::new(None::<String>);
    let disabled = Signal::derive({
        let auth = auth.clone();
        move || busy.get() || reconciliation_required.get() || !auth.is_authenticated()
    });

    let request_auth = auth.clone();
    let on_request = Callback::new(move |_| {
        if busy.try_get_untracked() != Some(false)
            || reconciliation_required.try_get_untracked() != Some(false)
        {
            return;
        }
        notice.set(None);
        let Some(input) =
            prepare_email_change_request(new_email.get_untracked(), password.get_untracked())
        else {
            error.set(Some(t_local(
                "profile.emailChangeRequired",
                "Enter a new email address and your current password.",
            )));
            return;
        };
        busy.set(true);
        error.set(None);
        set_password.set(String::new());
        set_confirmation.set(String::new());
        let auth = request_auth.clone();
        spawn_local(async move {
            if busy.try_get_untracked().is_none() {
                return;
            }
            let Some((token, tenant, _)) = email_change_credentials(&auth, active) else {
                let _ = busy.try_update(|pending| *pending = false);
                return;
            };
            let result =
                request_email_change(token, tenant, input.email, input.current_password).await;
            if busy.try_get_untracked().is_none() || auth.client_scope_untracked() != active {
                return;
            }
            match result {
                Ok(()) => {
                    notice.set(Some(t_local(
                        "profile.emailChangeRequested",
                        "Delivery of the confirmation token was requested. Check the new mailbox.",
                    )));
                }
                Err(failure) => error.set(Some(locale_stored.with_value(|locale| {
                    auth_transport_error_message(locale.as_deref(), &failure)
                }))),
            }
            busy.set(false);
        });
    });

    let on_confirm = Callback::new(move |_| {
        if busy.try_get_untracked() != Some(false)
            || reconciliation_required.try_get_untracked() != Some(false)
        {
            return;
        }
        notice.set(None);
        let Some(proof) = prepare_email_change_confirmation(confirmation.get_untracked()) else {
            error.set(Some(t_local(
                "profile.emailChangeTokenRequired",
                "Enter the confirmation token from your email.",
            )));
            return;
        };
        busy.set(true);
        error.set(None);
        set_confirmation.set(String::new());
        set_password.set(String::new());
        set_new_email.set(String::new());
        let auth = auth.clone();
        spawn_local(async move {
            if busy.try_get_untracked().is_none() {
                return;
            }
            let Some((token, tenant, actor)) = email_change_credentials(&auth, active) else {
                let _ = busy.try_update(|pending| *pending = false);
                return;
            };
            let result = confirm_email_change(token, tenant, proof).await;
            if busy.try_get_untracked().is_none() || auth.client_scope_untracked() != active {
                return;
            }
            match result {
                Ok(confirmed_email) => {
                    let reconciled = auth
                        .reconcile_account_email(active, &actor, &confirmed_email)
                        .await;
                    if busy.try_get_untracked().is_none() || auth.client_scope_untracked() != active
                    {
                        return;
                    }
                    if reconciled {
                        notice.set(Some(t_local(
                            "profile.emailChangeConfirmed",
                            "Email address updated. Other active sessions were signed out.",
                        )));
                    } else {
                        reconciliation_required.set(true);
                        error.set(Some(t_local(
                            "profile.emailChangeProfileUnconfirmed",
                            "Email address updated, but this profile could not be refreshed. Reload the page; do not reuse the token.",
                        )));
                    }
                }
                Err(_) => {
                    let refreshed = auth.refresh_account_email(active, &actor).await;
                    if busy.try_get_untracked().is_none() || auth.client_scope_untracked() != active
                    {
                        return;
                    }
                    if !refreshed {
                        reconciliation_required.set(true);
                    }
                    let (key, fallback) = if refreshed {
                        (
                            "profile.emailChangeUnconfirmed",
                            "Email change not confirmed. The current address was refreshed. Review it before requesting a new token.",
                        )
                    } else {
                        (
                            "profile.emailChangeRecoveryRequired",
                            "Email change not confirmed and the current address could not be refreshed. Reload this page before requesting a new token.",
                        )
                    };
                    error.set(Some(t_local(key, fallback)));
                }
            }
            busy.set(false);
        });
    });

    view! {
        <div class="grid gap-3 rounded-xl border border-border p-4">
            <h4 class="text-sm font-semibold text-card-foreground">
                {t_local("profile.emailChangeTitle", "Change email address")}
            </h4>
            <p class="text-sm text-muted-foreground">
                {t_local("profile.emailChangeHint", "Confirm ownership of the new mailbox. Your current address remains active until confirmation.")}
            </p>
            <fieldset disabled=move || disabled.get() class="grid gap-3">
                <FormField name="new_email" id="account-new-email">
                    <FormLabel>{t_local("profile.newEmailLabel", "New email address")}</FormLabel>
                    <FormInput value=new_email on_input=move |value: String| set_new_email.set(value)
                        placeholder="name@example.com" input_type="email" autocomplete="email"
                        omit_initial_value=true disabled=disabled />
                </FormField>
                <FormField name="current_password" id="account-email-current-password">
                    <FormLabel>{t_local("profile.currentPasswordLabel", "Current password")}</FormLabel>
                    <FormInput value=password on_input=move |value: String| set_password.set(value)
                        placeholder="********" input_type="password" autocomplete="current-password"
                        disabled=disabled />
                </FormField>
                <Button on_click=on_request disabled=disabled>
                    {t_local("profile.sendEmailChangeToken", "Send confirmation token")}
                </Button>
                <FormField name="confirmation" id="account-email-confirmation">
                    <FormLabel>{t_local("profile.emailChangeTokenLabel", "Confirmation token")}</FormLabel>
                    <FormInput value=confirmation on_input=move |value: String| set_confirmation.set(value)
                        placeholder="64-character token" autocomplete="one-time-code"
                        omit_initial_value=true disabled=disabled />
                </FormField>
                <Button on_click=on_confirm disabled=disabled>
                    {t_local("profile.confirmEmailChange", "Confirm new email")}
                </Button>
            </fieldset>
            <Show when=move || error.get().is_some()>
                <p role="alert" class="text-sm text-destructive">
                    {move || error.get().unwrap_or_default()}
                </p>
            </Show>
            <Show when=move || notice.get().is_some()>
                <p role="status" class="text-sm text-emerald-700 dark:text-emerald-400">
                    {move || notice.get().unwrap_or_default()}
                </p>
            </Show>
        </div>
    }
}
