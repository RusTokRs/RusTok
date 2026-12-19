use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::use_query_map;
use rustok_auth_ui::ui::leptos::hooks::use_tenant;
use rustok_forms_leptos::{Form, FormField, FormInput, FormLabel, SubmitButton};
use rustok_ui_core::UiRouteContext;
use rustok_ui_forms::FormState;

use crate::core::{
    AuthFormInputError, ConfirmationFailure, PasswordConfirmationInputError, confirmation_failure,
    prepare_password_confirmation, prepare_password_reset_link, prepare_password_reset_request,
};
use crate::i18n::t;
use crate::transport;

use super::public_confirmation::{ConfirmationCompletion, clear_finished_confirmation_link};

#[component]
pub fn ResetPassword<F, IV>(language_toggle: F) -> impl IntoView
where
    F: Fn() -> IV + 'static,
    IV: IntoView + 'static,
{
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale_stored = StoredValue::new(route_context.locale);
    let t_local = move |key: &str, fallback: &str| {
        locale_stored.with_value(|l| t(l.as_deref(), key, fallback))
    };

    let tenant_signal = use_tenant();
    let query = use_query_map();
    let query = query.get_untracked();
    let original_token = query.get("token").unwrap_or_default();
    let (initial_tenant, initial_token, confirmation_mode) = prepare_password_reset_link(
        query.get("tenant").unwrap_or_default(),
        || tenant_signal.get(),
        original_token.clone(),
    );
    let original_token = StoredValue::new(original_token);

    let (tenant, set_tenant) = signal(initial_tenant);
    let (email, set_email) = signal(String::new());
    let (token, set_token) = signal(initial_token);
    let (password, set_password) = signal(String::new());
    let (confirm_password, set_confirm_password) = signal(String::new());
    let form_state = RwSignal::new(FormState::idle());
    let set_form_state = form_state;
    let (success_message, set_success_message) = signal(Option::<String>::None);
    let (completed, set_completed) = signal(None::<ConfirmationCompletion>);

    let error_required_msg = StoredValue::new(t_local(
        "reset.errorRequired",
        "Tenant and email are required.",
    ));
    let confirm_required_msg = StoredValue::new(t_local(
        "reset.confirmRequired",
        "Tenant, reset token and new password are required.",
    ));
    let mismatch_msg =
        StoredValue::new(t_local("reset.passwordMismatch", "Passwords do not match."));

    let on_request = Callback::new(move |_| {
        if form_state
            .try_get_untracked()
            .is_none_or(|state| state.is_submitting)
        {
            return;
        }
        let request = match prepare_password_reset_request(tenant.get(), email.get()) {
            Ok(request) => request,
            Err(AuthFormInputError::MissingRequiredFields) => {
                set_form_state.set(FormState::with_form_error(error_required_msg.get_value()));
                return;
            }
        };

        set_form_state.set(FormState::submitting());
        set_success_message.set(None);

        spawn_local(async move {
            let result = transport::request_password_reset(request.email, request.tenant).await;
            if form_state.try_get_untracked().is_none() {
                return;
            }
            match result {
                Ok(_) => {
                    set_form_state.set(FormState::idle());
                    set_success_message.set(Some(t_local(
                        "reset.requestAccepted",
                        "If an account matches, a reset link will be sent.",
                    )));
                }
                Err(_) => set_form_state.set(FormState::with_form_error(t_local(
                    "reset.requestFailed",
                    "Could not request a reset link. Check the workspace and try again.",
                ))),
            }
        });
    });

    let on_confirm = Callback::new(move |_| {
        if completed
            .try_get_untracked()
            .is_none_or(|value| value.is_some())
            || form_state
                .try_get_untracked()
                .is_none_or(|state| state.is_submitting)
        {
            return;
        }
        let request = match prepare_password_confirmation(
            tenant.get(),
            token.get(),
            password.get(),
            confirm_password.get(),
        ) {
            Ok(request) => request,
            Err(PasswordConfirmationInputError::MissingRequiredFields) => {
                set_form_state.set(FormState::with_form_error(confirm_required_msg.get_value()));
                return;
            }
            Err(PasswordConfirmationInputError::PasswordMismatch) => {
                set_form_state.set(FormState::with_form_error(mismatch_msg.get_value()));
                return;
            }
        };

        set_form_state.set(FormState::submitting());
        set_success_message.set(None);

        spawn_local(async move {
            if form_state.try_get_untracked().is_none() {
                return;
            }
            let result = rustok_auth_ui::transport::confirm_password_reset(
                request.token,
                request.password,
                request.tenant,
            )
            .await;
            if form_state.try_get_untracked().is_none() {
                return;
            }
            let terminal = match result {
                Ok(()) => {
                    set_form_state.set(FormState::idle());
                    set_success_message.set(Some(t_local(
                        "reset.confirmSuccess",
                        "Your password has been updated. You can now sign in.",
                    )));
                    Some(ConfirmationCompletion::Confirmed)
                }
                Err(error) => {
                    let (key, fallback, terminal) = match confirmation_failure(error) {
                        ConfirmationFailure::UnusableToken => (
                            "reset.tokenUnusable",
                            "This reset token is invalid, expired, or already used. Request a new link.",
                            Some(ConfirmationCompletion::UnusableToken),
                        ),
                        ConfirmationFailure::Unconfirmed => (
                            "reset.confirmationUnconfirmed",
                            "We could not confirm whether your password changed. Try signing in with the new password first. If that does not work, request a new link.",
                            Some(ConfirmationCompletion::Unconfirmed),
                        ),
                        ConfirmationFailure::RejectedInput => (
                            "reset.rejectedInput",
                            "Check the reset token and password requirements, then try again.",
                            None,
                        ),
                        ConfirmationFailure::RateLimited => (
                            "reset.rateLimited",
                            "Too many requests. Wait before trying again.",
                            None,
                        ),
                        ConfirmationFailure::RejectedRequest => (
                            "reset.confirmRejected",
                            "The reset request was rejected. Check the workspace and try again.",
                            None,
                        ),
                    };
                    set_form_state.set(FormState::with_form_error(t_local(key, fallback)));
                    terminal
                }
            };
            if let Some(terminal) = terminal {
                set_completed.set(Some(terminal));
                set_token.set(String::new());
                set_password.set(String::new());
                set_confirm_password.set(String::new());
                original_token.with_value(|value| clear_finished_confirmation_link(value));
            }
        });
    });

    view! {
        <section class="grid min-h-screen grid-cols-1 lg:grid-cols-[1.2fr_1fr]">
            <aside class="flex flex-col justify-center gap-6 bg-primary p-6 text-primary-foreground sm:p-12 lg:p-16">
                <span class="inline-flex w-fit items-center rounded-full bg-primary-foreground/10 px-3 py-1 text-xs font-semibold text-primary-foreground/80">
                    {t_local("reset.badge", "Password recovery")}
                </span>
                <h1 class="text-3xl font-semibold sm:text-4xl">{t_local("reset.heroTitle", "Recover access safely")}</h1>
                <p class="text-lg text-primary-foreground/80">
                    {t_local("reset.heroSubtitle", "Request a reset email, then finish the update with a secure token.")}
                </p>
                <div class="grid gap-2">
                    <p class="text-sm font-semibold">
                        {t_local("reset.heroListTitle", "Token-based flow")}
                    </p>
                    <p class="text-sm text-primary-foreground/75">
                        {t_local("reset.heroListSubtitle", "Reset tokens expire automatically for better security.")}
                    </p>
                </div>
            </aside>
            <div class="flex flex-col justify-center gap-7 min-w-0 bg-background p-4 sm:p-12 lg:p-20">
                <div class="flex flex-col min-w-0 gap-5 rounded-xl border border-border bg-card p-4 shadow-md sm:p-8">
                    <div>
                        <h2 class="text-2xl font-semibold text-card-foreground">
                            {if confirmation_mode {
                                t_local("reset.confirmTitle", "Set a new password")
                            } else {
                                t_local("reset.title", "Request reset email")
                            }}
                        </h2>
                        <p class="text-muted-foreground">
                            {if confirmation_mode {
                                t_local("reset.confirmSubtitle", "Enter the token from your email and choose a new password.")
                            } else {
                                t_local("reset.subtitle", "We'll send a secure reset link to your inbox.")
                            }}
                        </p>
                    </div>
                    <div class="flex items-center justify-between gap-3 text-sm text-muted-foreground">
                        <span>{t_local("reset.languageLabel", "Language")}</span>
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
                    {if confirmation_mode {
                        view! {
                            <Show when=move || completed.get().is_none()>
                                <Form state=form_state auto_submitting=false method="post" on_submit=on_confirm class="grid gap-4">
                                    <FormField name="tenant" id="reset-confirm-tenant">
                                        <FormLabel>{t_local("reset.tenantLabel", "Tenant Slug")}</FormLabel>
                                        <FormInput value=tenant on_input=move |value: String| set_tenant.set(value) required=true placeholder="demo" autocomplete="organization" />
                                    </FormField>
                                    <FormField name="token" id="reset-token">
                                        <FormLabel>{t_local("reset.tokenLabel", "Reset token")}</FormLabel>
                                        <FormInput value=token on_input=move |value: String| set_token.set(value) required=true placeholder="reset-token" autocomplete="off" omit_initial_value=true />
                                    </FormField>
                                    <FormField name="password" id="reset-password">
                                        <FormLabel>{t_local("reset.newPasswordLabel", "New password")}</FormLabel>
                                        <FormInput value=password on_input=move |value: String| set_password.set(value) required=true input_type="password" autocomplete="new-password" />
                                    </FormField>
                                    <FormField name="confirm_password" id="reset-confirm-password">
                                        <FormLabel>{t_local("reset.confirmPasswordLabel", "Confirm new password")}</FormLabel>
                                        <FormInput value=confirm_password on_input=move |value: String| set_confirm_password.set(value) required=true input_type="password" autocomplete="new-password" />
                                    </FormField>
                                    <SubmitButton full_width=true submitting_text=t_local("reset.confirmSubmitting", "Updating password...")>{t_local("reset.confirmSubmit", "Update password")}</SubmitButton>
                                </Form>
                            </Show>
                        }
                        .into_any()
                    } else {
                        view! {
                            <Form state=form_state auto_submitting=false method="post" on_submit=on_request class="grid gap-4">
                                <FormField name="tenant" id="reset-request-tenant">
                                    <FormLabel>{t_local("reset.tenantLabel", "Tenant Slug")}</FormLabel>
                                    <FormInput value=tenant on_input=move |value: String| set_tenant.set(value) required=true placeholder="demo" autocomplete="organization" />
                                </FormField>
                                <FormField name="email" id="reset-email">
                                    <FormLabel>{t_local("reset.emailLabel", "Email")}</FormLabel>
                                    <FormInput value=email on_input=move |value: String| set_email.set(value) required=true input_type="email" placeholder="admin@rustok.io" autocomplete="email" omit_initial_value=true />
                                </FormField>
                                <SubmitButton full_width=true submitting_text=t_local("reset.requestSubmitting", "Sending...")>{t_local("reset.requestSubmit", "Send reset link")}</SubmitButton>
                            </Form>
                        }
                        .into_any()
                    }}
                    <Show when=move || matches!(completed.get(), Some(ConfirmationCompletion::Unconfirmed | ConfirmationCompletion::UnusableToken))>
                        <a class="text-primary underline underline-offset-4" href="./reset-password" rel="external noreferrer">
                            {t_local("reset.title", "Request reset email")}
                        </a>
                    </Show>
                    <div class="flex flex-wrap justify-between gap-3 text-sm">
                        <a class="text-primary hover:underline underline-offset-4" href="./login" rel="external noreferrer">
                            {t_local("reset.loginLink", "Back to sign in")}
                        </a>
                        <a class="text-primary hover:underline underline-offset-4" href="./register" rel="external noreferrer">
                            {t_local("reset.registerLink", "Create account")}
                        </a>
                    </div>
                </div>
            </div>
        </section>
    }
}
