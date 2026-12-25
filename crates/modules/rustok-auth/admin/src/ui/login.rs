use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::use_navigate;
use rustok_auth_ui::ui::leptos::hooks::use_auth;
use rustok_forms_leptos::{FormContext, FormField, FormInput, FormLabel, SubmitButton};
use rustok_ui_core::UiRouteContext;
use rustok_ui_forms::FormState;

use crate::core::{
    AuthFormInputError, CredentialFormFailure, credential_form_failure, prepare_login_request,
};
use crate::i18n::t;

#[component]
pub fn Login<F, IV>(
    language_toggle: F,
    #[prop(optional)] interface_locale: Option<Signal<String>>,
) -> impl IntoView
where
    F: Fn() -> IV + 'static,
    IV: IntoView + 'static,
{
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale_stored = StoredValue::new(route_context.locale);
    let t_local = move |key: &str, fallback: &str| {
        let selected = interface_locale.map(|locale| locale.get());
        locale_stored.with_value(|route_locale| {
            t(
                selected.as_deref().or(route_locale.as_deref()),
                key,
                fallback,
            )
        })
    };

    let auth = use_auth();
    let navigate = use_navigate();

    let binding = Resource::new_blocking(|| (), |_| crate::transport::login_tenant());
    let (tenant, set_tenant) = signal(String::new());
    let (email, set_email) = signal(String::new());
    let (password, set_password) = signal(String::new());
    let form_state = RwSignal::new(FormState::idle());
    let set_form_state = form_state;
    provide_context(FormContext::from_rw(form_state));

    let on_submit = Callback::new(move |_| {
        if form_state
            .try_get_untracked()
            .is_none_or(|state| state.is_submitting)
        {
            return;
        }
        let Some(Ok(selection)) = binding.get_untracked() else {
            return;
        };
        let slug = crate::core::login_tenant_slug(&selection, tenant.get());
        let request = match prepare_login_request(slug, email.get(), password.get()) {
            Ok(request) => request,
            Err(AuthFormInputError::MissingRequiredFields) => {
                set_form_state.set(FormState::with_form_error(t_local(
                    "auth.errorRequired",
                    "Please fill in all fields",
                )));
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
                .sign_in(request.email, request.password, request.tenant)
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
                            "auth.errorSignInFailed",
                            "Sign-in failed. Check your credentials or verify your email.",
                        ),
                        CredentialFormFailure::RateLimited => (
                            "auth.credentialRateLimited",
                            "Too many attempts. Wait before trying again.",
                        ),
                        CredentialFormFailure::Unconfirmed => (
                            "auth.sessionUnavailable",
                            "Sign-in could not be confirmed. Check whether you are signed in before trying again.",
                        ),
                    };
                    set_form_state.set(FormState::with_form_error(t_local(key, fallback)));
                }
            }
        });
    });
    #[cfg(feature = "ssr")]
    let action = (use_context::<rustok_ui_transport::UiTransportPath>()
        == Some(rustok_ui_transport::UiTransportPath::Graphql))
    .then_some(crate::transport::SIGN_IN_FORM);
    #[cfg(not(feature = "ssr"))]
    let action: Option<&str> = None;

    view! {
        <section class="relative min-h-screen flex-col items-center justify-center bg-background md:grid lg:max-w-none lg:grid-cols-2 lg:px-0">
            <aside class="relative hidden h-full flex-col overflow-hidden bg-zinc-900 p-10 text-white lg:flex">
                <div class="relative z-20 flex items-center text-lg font-medium">
                    <svg
                        xmlns="http://www.w3.org/2000/svg"
                        viewBox="0 0 24 24"
                        fill="none"
                        stroke="currentColor"
                        stroke-width="2"
                        stroke-linecap="round"
                        stroke-linejoin="round"
                        class="mr-2 h-6 w-6"
                    >
                        <path d="M15 6v12a3 3 0 1 0 3-3H6a3 3 0 1 0 3 3V6a3 3 0 1 0-3 3h12a3 3 0 1 0-3-3" />
                    </svg>
                    "RusTok Admin"
                </div>
                <div class="absolute inset-0 opacity-40 [background-image:linear-gradient(to_right,rgba(255,255,255,.12)_1px,transparent_1px),linear-gradient(to_bottom,rgba(255,255,255,.12)_1px,transparent_1px)] [background-size:34px_34px] [mask-image:radial-gradient(420px_circle_at_center,white,transparent)]" />
                <div class="relative z-20 mt-auto space-y-2">
                    <p class="text-lg">
                        {move || t_local("auth.heroSubtitle", "Manage content, modules and access in one place.")}
                    </p>
                    <p class="text-sm text-white/70">"RusTok Team"</p>
                </div>
            </aside>

            <div class="flex min-w-0 min-h-screen items-center justify-center p-4 lg:p-8">
                <div class="flex w-full max-w-md flex-col items-center justify-center space-y-6">
                    <div class="flex flex-col space-y-2 text-center">
                        <h1 class="text-2xl font-semibold tracking-tight">
                            {move || t_local("auth.title", "Sign in to admin")}
                        </h1>
                        <p class="text-sm text-muted-foreground">
                            {move || t_local("auth.subtitle", "Enter your credentials to access the control panel.")}
                        </p>
                    </div>

                    <div class="flex w-full items-center justify-center gap-3 text-sm text-muted-foreground">
                        <span>{move || t_local("auth.languageLabel", "Language")}</span>
                        {language_toggle()}
                    </div>

                    <form method="post" action=action class="w-full space-y-4" on:submit=move |event| {
                        event.prevent_default();
                        on_submit.run(());
                    }>
                        <Show when=move || form_state.get().form_error.is_some()>
                            <div role="alert" class="rounded-md bg-destructive/10 border border-destructive/20 px-4 py-2 text-sm text-destructive [overflow-wrap:anywhere]">
                                {move || form_state.get().form_error.unwrap_or_default()}
                            </div>
                        </Show>
                        <Suspense fallback=|| ()>
                            {move || binding.get().map(|result| match result {
                                Err(()) => view! {
                                    <p role="alert" class="text-sm text-destructive">
                                        {move || t_local("auth.loginOptionsUnavailable", "Sign-in settings are unavailable. Reload the page to retry.")}
                                    </p>
                                }.into_any(),
                                Ok(selection) => {
                                    let manual = matches!(selection, rustok_api::context::LoginTenant::Select);
                                    view! {
                                        <fieldset disabled=move || form_state.get().is_submitting class="space-y-4">
                                            {manual.then(|| view! {
                                                <FormField name="tenant" id="signin-tenant">
                                                    <FormLabel>{move || t_local("auth.tenantLabel", "Tenant Slug")}</FormLabel>
                                                    <FormInput value=tenant on_input=move |value: String| set_tenant.set(value) required=true placeholder="demo" autocomplete="organization" />
                                                </FormField>
                                            })}
                                            <FormField name="email" id="signin-email">
                                                <FormLabel>{move || t_local("auth.emailLabel", "Email")}</FormLabel>
                                                <FormInput value=email on_input=move |value: String| set_email.set(value) required=true input_type="email" placeholder="admin@rustok.io" autocomplete="username" omit_initial_value=true />
                                            </FormField>
                                            <FormField name="password" id="signin-password">
                                                <FormLabel>{move || t_local("auth.passwordLabel", "Password")}</FormLabel>
                                                <FormInput value=password on_input=move |value: String| set_password.set(value) required=true input_type="password" placeholder="********" autocomplete="current-password" />
                                            </FormField>
                                            <SubmitButton full_width=true>
                                                {move || t_local("auth.submit", "Continue")}
                                            </SubmitButton>
                                        </fieldset>
                                    }.into_any()
                                }
                            })}
                        </Suspense>
                    </form>

                    <p class="px-8 text-center text-sm text-muted-foreground">
                        <a class="hover:text-primary underline underline-offset-4" href="./register">
                            {move || t_local("auth.registerLink", "Create account")}
                        </a>
                        " · "
                        <a class="hover:text-primary underline underline-offset-4" href="./reset">
                            {move || t_local("auth.resetLink", "Forgot password?")}
                        </a>
                        " · "
                        <a class="hover:text-primary underline underline-offset-4" href="./verify-email">
                            {move || t_local("auth.verifyEmailLink", "Verify email")}
                        </a>
                    </p>
                </div>
            </div>
        </section>
    }
}
