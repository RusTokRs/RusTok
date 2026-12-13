use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::{use_navigate, use_query_map};
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant};
use rustok_ui_core::UiRouteContext;
use rustok_ui_forms::FormState;
use rustok_forms_leptos::{Form, FormField, FormInput, FormLabel, SubmitButton};

use crate::core::{ConfirmationFailure, confirmation_failure};
use crate::i18n::t;
use crate::ui::components::Button;

use super::public_confirmation::{ConfirmationCompletion, clear_finished_confirmation_link};

/// Public email-verification screen. The token may be pasted from the email
/// or supplied as a query parameter by a custom verification link.
#[component]
pub fn VerifyEmail<F, IV>(language_toggle: F) -> impl IntoView
where
    F: Fn() -> IV + 'static,
    IV: IntoView + 'static,
{
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale_stored = StoredValue::new(route_context.locale);
    let t_local = move |key: &str, fallback: &str| {
        locale_stored.with_value(|locale| t(locale.as_deref(), key, fallback))
    };

    let auth = use_auth();
    let navigate = use_navigate();
    let query = use_query_map();
    let initial_user = auth.user().get_untracked();
    let tenant_from_context = use_tenant().get().unwrap_or_default();
    let query_values = query.get_untracked();
    let initial_tenant = query_values
        .get("tenant")
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(tenant_from_context);
    let initial_email = query_values
        .get("email")
        .filter(|value| !value.trim().is_empty())
        .or_else(|| initial_user.map(|user| user.email))
        .unwrap_or_default();
    let initial_token = query_values.get("token").unwrap_or_default();

    let (tenant, set_tenant) = signal(initial_tenant);
    let (email, set_email) = signal(initial_email);
    let original_token = StoredValue::new(initial_token.clone());
    let (token, set_token) = signal(initial_token);
    let form_state = RwSignal::new(FormState::idle());
    let set_form_state = form_state;
    let (success_message, set_success_message) = signal(Option::<String>::None);
    let (completed, set_completed) = signal(None::<ConfirmationCompletion>);

    let required_resend = StoredValue::new(t_local(
        "verifyEmail.resendRequired",
        "Tenant and email are required.",
    ));
    let required_confirm = StoredValue::new(t_local(
        "verifyEmail.confirmRequired",
        "Tenant and verification token are required.",
    ));

    let on_resend = Callback::new(move |_| {
        if form_state
            .try_get_untracked()
            .is_none_or(|state| state.is_submitting)
            || completed
                .try_get_untracked()
                .is_none_or(|value| matches!(value, Some(ConfirmationCompletion::Confirmed)))
        {
            return;
        }
        let tenant_value = tenant.get_untracked().trim().to_string();
        let email_value = email.get_untracked().trim().to_string();
        if tenant_value.is_empty() || email_value.is_empty() {
            set_form_state.set(FormState::with_form_error(required_resend.get_value()));
            return;
        }

        set_form_state.set(FormState::submitting());
        set_success_message.set(None);

        spawn_local(async move {
            let result =
                rustok_auth_ui::transport::request_email_verification(email_value, tenant_value)
                    .await;
            if form_state.try_get_untracked().is_none() {
                return;
            }
            match result {
                Ok(()) => {
                    // A new request reopens manual entry, never the retired token.
                    if completed.get_untracked().is_some() {
                        set_token.set(String::new());
                        set_completed.set(None);
                    }
                    set_form_state.set(FormState::idle());
                    set_success_message.set(Some(t_local(
                        "verifyEmail.resendSuccess",
                        "If this account requires verification, a new email will be sent.",
                    )));
                }
                Err(_) => set_form_state.set(FormState::with_form_error(t_local(
                    "verifyEmail.resendFailed",
                    "Could not request a verification email. Check the workspace and try again.",
                ))),
            }
        });
    });

    let auth_for_confirm = auth.clone();
    let on_confirm = Callback::new(move |_| {
        if form_state
            .try_get_untracked()
            .is_none_or(|state| state.is_submitting)
            || completed
                .try_get_untracked()
                .is_none_or(|value| value.is_some())
        {
            return;
        }
        let tenant_value = tenant.get_untracked().trim().to_string();
        let token_value = token.get_untracked().trim().to_string();
        if tenant_value.is_empty() || token_value.is_empty() {
            set_form_state.set(FormState::with_form_error(required_confirm.get_value()));
            return;
        }

        set_form_state.set(FormState::submitting());
        set_success_message.set(None);

        let auth = auth_for_confirm.clone();
        let scope = auth.client_scope_untracked();
        let registration_session = auth.session().get_untracked().filter(|session| {
            session.tenant == tenant_value
                && auth
                    .user()
                    .get_untracked()
                    .is_some_and(|user| user.email_verification_required)
        });
        spawn_local(async move {
            if form_state.try_get_untracked().is_none() {
                return;
            }
            let result =
                rustok_auth_ui::transport::confirm_email_verification(token_value, tenant_value)
                    .await;
            if form_state.try_get_untracked().is_none() {
                return;
            }

            match result {
                Ok(()) => {
                    set_completed.set(Some(ConfirmationCompletion::Confirmed));
                    set_token.set(String::new());
                    original_token.with_value(|value| clear_finished_confirmation_link(value));
                    // Only the unchanged, same-tenant registration session may
                    // be refreshed after a positive owner acknowledgement.
                    let refresh_succeeded = registration_session.is_some()
                        && scope.is_ready()
                        && auth.client_scope_untracked() == scope
                        && auth.session().try_get_untracked().flatten() == registration_session
                        && auth.refresh_session().await.is_ok()
                        && untrack(|| auth.is_authenticated());
                    if form_state.try_get_untracked().is_none() {
                        return;
                    }
                    set_form_state.set(FormState::idle());
                    let (key, fallback) = if refresh_succeeded {
                        (
                            "verifyEmail.confirmSuccess",
                            "Your email address has been confirmed.",
                        )
                    } else {
                        (
                            "verifyEmail.confirmedLoginRequired",
                            "Your email address has been confirmed. Sign in to continue.",
                        )
                    };
                    set_success_message.set(Some(t_local(key, fallback)));
                }
                Err(error) => {
                    let (key, fallback, terminal) = match confirmation_failure(error) {
                        ConfirmationFailure::UnusableToken => (
                            "verifyEmail.tokenUnusable",
                            "This code is invalid, expired, or already used. Try signing in or request a new email.",
                            Some(ConfirmationCompletion::UnusableToken),
                        ),
                        ConfirmationFailure::Unconfirmed => (
                            "verifyEmail.confirmationUnconfirmed",
                            "We could not confirm whether your email was verified. Try signing in first. If you still need verification, request a new email.",
                            Some(ConfirmationCompletion::Unconfirmed),
                        ),
                        ConfirmationFailure::RateLimited => (
                            "verifyEmail.rateLimited",
                            "Too many requests. Wait before trying again.",
                            None,
                        ),
                        _ => (
                            "verifyEmail.confirmRejected",
                            "The verification request was rejected. Check the workspace and code, then try again.",
                            None,
                        ),
                    };
                    if let Some(terminal) = terminal {
                        set_completed.set(Some(terminal));
                        set_token.set(String::new());
                        original_token.with_value(|value| clear_finished_confirmation_link(value));
                    }
                    set_form_state.set(FormState::with_form_error(t_local(key, fallback)));
                }
            }
        });
    });

    let on_continue = {
        let auth = auth.clone();
        let navigate = navigate.clone();
        Callback::new(move |_| {
            if auth.is_authenticated() {
                navigate("/dashboard", Default::default());
            } else {
                navigate("/login", Default::default());
            }
        })
    };
    let confirmed =
        Signal::derive(move || matches!(completed.get(), Some(ConfirmationCompletion::Confirmed)));
    let auth_for_continue = auth.clone();

    view! {
        <section class="grid min-h-screen grid-cols-1 lg:grid-cols-[1.2fr_1fr]">
            <aside class="flex flex-col justify-center gap-6 bg-primary p-6 text-primary-foreground sm:p-12 lg:p-16">
                <span class="inline-flex w-fit items-center rounded-full bg-primary-foreground/10 px-3 py-1 text-xs font-semibold text-primary-foreground/80">
                    {t_local("verifyEmail.badge", "Email verification")}
                </span>
                <h1 class="text-3xl font-semibold sm:text-4xl">
                    {t_local("verifyEmail.heroTitle", "Confirm your email address")}
                </h1>
                <p class="text-lg text-primary-foreground/80">
                    {t_local(
                        "verifyEmail.heroSubtitle",
                        "Enter the verification token sent to your inbox to finish activating your account.",
                    )}
                </p>
            </aside>
            <div class="flex flex-col justify-center gap-7 min-w-0 bg-background p-4 sm:p-12 lg:p-20">
                <div class="flex flex-col min-w-0 gap-5 rounded-xl border border-border bg-card p-4 shadow-md sm:p-8">
                    <div>
                        <h2 class="text-2xl font-semibold text-card-foreground">
                            {t_local("verifyEmail.title", "Verify your email")}
                        </h2>
                        <p class="text-muted-foreground">
                            {t_local(
                                "verifyEmail.subtitle",
                                "You can confirm with the token from your email or request another message.",
                            )}
                        </p>
                    </div>
                    <div class="flex items-center justify-between gap-3 text-sm text-muted-foreground">
                        <span>{t_local("verifyEmail.languageLabel", "Language")}</span>
                        {language_toggle()}
                    </div>
                    <Show when=move || form_state.get().form_error.is_some()>
                        <div role="alert" class="rounded-md bg-destructive/10 border border-destructive/20 px-4 py-2 text-sm text-destructive [overflow-wrap:anywhere]">
                            {move || form_state.get().form_error.unwrap_or_default()}
                        </div>
                    </Show>
                    <Show when=move || success_message.get().is_some()>
                        <div role="status" class="rounded-md bg-emerald-100 border border-emerald-200 px-4 py-2 text-sm text-emerald-700 dark:bg-emerald-900/30 dark:text-emerald-400">
                            {move || success_message.get().unwrap_or_default()}
                        </div>
                    </Show>
                    <Show when=move || !confirmed.get()>
                        <FormField name="tenant" id="verify-tenant">
                            <FormLabel>{t_local("verifyEmail.tenantLabel", "Tenant Slug")}</FormLabel>
                            <FormInput value=tenant on_input=move |value: String| set_tenant.set(value) required=true placeholder="demo" autocomplete="organization" disabled=Signal::derive(move || form_state.get().is_submitting) />
                        </FormField>
                        <Form state=form_state auto_submitting=false method="post" on_submit=on_resend class="grid gap-4">
                            <FormField name="email" id="verify-email">
                                <FormLabel>{t_local("verifyEmail.emailLabel", "Email")}</FormLabel>
                                <FormInput value=email on_input=move |value: String| set_email.set(value) required=true input_type="email" placeholder="admin@rustok.io" autocomplete="email" omit_initial_value=true />
                            </FormField>
                            <SubmitButton full_width=true>{t_local("verifyEmail.resendSubmit", "Resend verification email")}</SubmitButton>
                        </Form>
                    </Show>
                    <Show when=move || completed.get().is_none()>
                        <Form state=form_state auto_submitting=false method="post" on_submit=on_confirm class="grid gap-3 border-t border-border pt-4">
                            <FormField name="token" id="verify-token">
                                <FormLabel>{t_local("verifyEmail.tokenLabel", "Verification token")}</FormLabel>
                                <FormInput value=token on_input=move |value: String| set_token.set(value) required=true placeholder="verification-token" autocomplete="off" omit_initial_value=true />
                            </FormField>
                            <SubmitButton full_width=true>{t_local("verifyEmail.confirmSubmit", "Confirm email")}</SubmitButton>
                        </Form>
                    </Show>
                    <Show when=move || {
                        !form_state.get().is_submitting && (confirmed.get()
                            || auth_for_continue
                                .user()
                                .get()
                                .is_some_and(|user| !user.email_verification_required))
                    }>
                        <Button on_click=on_continue class="w-full">
                            {t_local("verifyEmail.continue", "Continue")}
                        </Button>
                    </Show>
                    <div class="text-center text-sm">
                        <a class="text-primary hover:underline underline-offset-4" href="./login" rel="external noreferrer">
                            {t_local("verifyEmail.loginLink", "Back to sign in")}
                        </a>
                    </div>
                </div>
            </div>
        </section>
    }
}
