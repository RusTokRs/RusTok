use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::use_navigate;
use rustok_auth_ui::ui::leptos::hooks::use_auth;
use rustok_forms_leptos::{Form, FormError, FormField, FormInput, FormLabel, SubmitButton};
use rustok_ui_core::UiRouteContext;
use rustok_ui_forms::FormState;

use crate::core::{
    AuthFormInputError, CredentialFormFailure, credential_form_failure, prepare_register_request,
};
use crate::i18n::t;

#[component]
pub fn Register<F, IV>(language_toggle: F) -> impl IntoView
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
    let navigate = use_navigate();

    let (tenant, set_tenant) = signal(String::new());
    let (email, set_email) = signal(String::new());
    let (name, set_name) = signal(String::new());
    let (password, set_password) = signal(String::new());
    let form_state = RwSignal::new(FormState::idle());
    let set_form_state = form_state;

    let error_required_msg = StoredValue::new(t_local(
        "register.errorRequired",
        "Fill in tenant, email, and password.",
    ));

    let on_submit = Callback::new(move |_| {
        if form_state
            .try_get_untracked()
            .is_none_or(|state| state.is_submitting)
        {
            return;
        }
        let request =
            match prepare_register_request(tenant.get(), email.get(), password.get(), name.get()) {
                Ok(request) => request,
                Err(AuthFormInputError::MissingRequiredFields) => {
                    set_form_state.set(FormState::with_form_error(error_required_msg.get_value()));
                    return;
                }
            };
        let auth = auth.clone();
        let navigate = navigate.clone();

        set_form_state.set(FormState::submitting());

        spawn_local(async move {
            if form_state.try_get_untracked().is_none() {
                return;
            }
            let result = auth
                .sign_up(
                    request.email,
                    request.password,
                    request.name,
                    request.tenant,
                )
                .await;
            if form_state.try_get_untracked().is_none() {
                return;
            }
            set_password.set(String::new());
            match result {
                Ok(()) => {
                    let verification_required = auth
                        .user()
                        .get_untracked()
                        .is_some_and(|user| user.email_verification_required);
                    set_form_state.set(FormState::idle());
                    // The verification page reads the confirmed provider projection.
                    // Do not put the submitted mailbox in a browser URL.
                    let destination = if verification_required {
                        "/verify-email"
                    } else {
                        "/dashboard"
                    };
                    navigate(destination, Default::default());
                }
                Err(error) => {
                    let (key, fallback) = match credential_form_failure(error) {
                        CredentialFormFailure::Rejected => (
                            "register.errorFailed",
                            "Registration could not be completed. If you already have an account, sign in; otherwise try again.",
                        ),
                        CredentialFormFailure::RateLimited => (
                            "register.credentialRateLimited",
                            "Too many attempts. Wait before trying again.",
                        ),
                        CredentialFormFailure::Unconfirmed => (
                            "register.sessionUnavailable",
                            "Registration could not be confirmed. Try signing in before registering again.",
                        ),
                    };
                    set_form_state.set(FormState::with_form_error(t_local(key, fallback)));
                }
            }
        });
    });

    view! {
        <section class="grid min-h-screen grid-cols-1 lg:grid-cols-[1.2fr_1fr]">
            <aside class="flex flex-col justify-center gap-6 bg-primary p-6 text-primary-foreground sm:p-12 lg:p-16">
                <span class="inline-flex w-fit items-center rounded-full bg-primary-foreground/10 px-3 py-1 text-xs font-semibold text-primary-foreground/80">
                    {t_local("register.badge", "Admin Onboarding")}
                </span>
                <h1 class="text-3xl font-semibold sm:text-4xl">{t_local("register.heroTitle", "Launch your admin workspace")}</h1>
                <p class="text-lg text-primary-foreground/80">{t_local("register.heroSubtitle", "Create a secure admin account, accept invitations, and verify email access in one streamlined flow.")}</p>
                <div class="grid gap-2">
                    <p class="text-sm font-semibold">
                        {t_local("register.heroListTitle", "Parallel-ready onboarding")}
                    </p>
                    <p class="text-sm text-primary-foreground/75">
                        {t_local("register.heroListSubtitle", "Sign-up, invites, and verification can ship independently without blocking login.")}
                    </p>
                </div>
            </aside>
            <div class="flex flex-col justify-center gap-7 min-w-0 bg-background p-4 sm:p-12 lg:p-20">
                <div class="flex flex-col min-w-0 gap-5 rounded-xl border border-border bg-card p-4 shadow-md sm:p-8">
                    <div>
                        <h2 class="text-2xl font-semibold text-card-foreground">
                            {t_local("register.title", "Create admin account")}
                        </h2>
                        <p class="text-muted-foreground">
                            {t_local("register.subtitle", "Invite your team or register with a tenant slug.")}
                        </p>
                    </div>
                    <div class="flex items-center justify-between gap-3 text-sm text-muted-foreground">
                        <span>{t_local("register.languageLabel", "Language")}</span>
                        {language_toggle()}
                    </div>
                    <Form state=form_state auto_submitting=false method="post" on_submit=on_submit class="grid gap-4">
                        <FormError />
                        <FormField name="tenant" id="register-tenant">
                            <FormLabel>{t_local("register.tenantLabel", "Tenant Slug")}</FormLabel>
                            <FormInput value=tenant on_input=move |value: String| set_tenant.set(value) required=true placeholder="demo" autocomplete="organization" />
                        </FormField>
                        <FormField name="email" id="register-email">
                            <FormLabel>{t_local("register.emailLabel", "Work email")}</FormLabel>
                            <FormInput value=email on_input=move |value: String| set_email.set(value) required=true input_type="email" placeholder="admin@rustok.io" autocomplete="email" omit_initial_value=true />
                        </FormField>
                        <FormField name="name" id="register-name">
                            <FormLabel>{t_local("register.nameLabel", "Full name")}</FormLabel>
                            <FormInput value=name on_input=move |value: String| set_name.set(value) placeholder="Alex Morgan" autocomplete="name" />
                        </FormField>
                        <FormField name="password" id="register-password">
                            <FormLabel>{t_local("register.passwordLabel", "Password")}</FormLabel>
                            <FormInput value=password on_input=move |value: String| set_password.set(value) required=true input_type="password" placeholder="••••••••" autocomplete="new-password" aria_describedby="register-password-hint" />
                        </FormField>
                        <p id="register-password-hint" class="text-sm text-muted-foreground [overflow-wrap:anywhere]">
                            {t_local("register.passwordHint", "Use 10+ characters with upper/lowercase, numbers, and symbols.")}
                        </p>
                        <SubmitButton full_width=true>{t_local("register.submit", "Create account")}</SubmitButton>
                    </Form>
                    <div class="flex flex-wrap justify-between gap-3 text-sm">
                        <a class="text-primary hover:underline underline-offset-4" href="./login">
                            {t_local("register.loginLink", "Back to sign in")}
                        </a>
                        <a class="text-primary hover:underline underline-offset-4" href="./reset">
                            {t_local("register.resetLink", "Reset password")}
                        </a>
                    </div>
                </div>
            </div>
        </section>
    }
}
