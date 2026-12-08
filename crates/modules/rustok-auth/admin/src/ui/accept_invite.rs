use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::use_query_map;
use rustok_ui_core::UiRouteContext;
use rustok_ui_forms::FormState;
use rustok_ui_leptos::{Button, Input, Label};

use crate::core::{
    ConfirmationFailure, PasswordConfirmationInputError, confirmation_failure,
    prepare_password_confirmation,
};
use crate::i18n::t;

use super::public_confirmation::{ConfirmationCompletion, clear_finished_confirmation_link};

/// Public, single-use invitation. Accepting it never replaces the browser's
/// session; signing in as the invited account is a separate user action.
#[component]
pub fn AcceptInvite<F, IV>(language_toggle: F) -> impl IntoView
where
    F: Fn() -> IV + 'static,
    IV: IntoView + 'static,
{
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale_stored = StoredValue::new(route_context.locale);
    let t_local = move |key: &str, fallback: &str| {
        locale_stored.with_value(|l| t(l.as_deref(), key, fallback))
    };

    let query = use_query_map().get_untracked();
    let (token, set_token) = signal(query.get("token").unwrap_or_default());
    let (tenant, set_tenant) = signal(query.get("tenant").unwrap_or_default());
    let (name, set_name) = signal(String::new());
    let (password, set_password) = signal(String::new());
    let (confirm_password, set_confirm_password) = signal(String::new());
    let (form_state, set_form_state) = signal(FormState::idle());
    let (completed, set_completed) = signal(None::<ConfirmationCompletion>);
    let (verification_href, set_verification_href) = signal(None::<String>);

    let on_submit = move |event: leptos::ev::SubmitEvent| {
        event.prevent_default();
        if completed
            .try_get_untracked()
            .is_none_or(|value| value.is_some())
            || form_state
                .try_get_untracked()
                .is_none_or(|state| state.is_submitting)
        {
            return;
        }
        let original_token = token.get_untracked();
        let request = match prepare_password_confirmation(
            tenant.get_untracked(),
            original_token.clone(),
            password.get_untracked(),
            confirm_password.get_untracked(),
        ) {
            Ok(request) => request,
            Err(error) => {
                let (key, fallback) = match error {
                    PasswordConfirmationInputError::MissingRequiredFields => (
                        "acceptInvite.errorRequired",
                        "Fill in the workspace and choose a password.",
                    ),
                    PasswordConfirmationInputError::PasswordMismatch => {
                        ("acceptInvite.errorMismatch", "Passwords do not match.")
                    }
                };
                set_form_state.set(FormState::with_form_error(t_local(key, fallback)));
                return;
            }
        };
        let name_value = name.get_untracked().trim().to_owned();
        set_form_state.set(FormState::submitting());

        spawn_local(async move {
            let result = rustok_auth_ui::transport::accept_invite(
                request.token,
                request.password,
                (!name_value.is_empty()).then_some(name_value),
                request.tenant.clone(),
            )
            .await;
            if form_state.try_get_untracked().is_none() {
                return;
            }
            let terminal = match result {
                Ok(()) => {
                    // Verification is optional and receives only the workspace,
                    // not the invitation credential or the invited mailbox.
                    if let Ok(query) = serde_urlencoded::to_string([("tenant", request.tenant)]) {
                        set_verification_href.set(Some(format!("/verify-email?{query}")));
                    }
                    set_form_state.set(FormState::idle());
                    ConfirmationCompletion::Confirmed
                }
                Err(error) => {
                    let (key, fallback, terminal) = match confirmation_failure(error) {
                        ConfirmationFailure::UnusableToken => (
                            "acceptInvite.tokenUnusable",
                            "This link is invalid, expired or already used. If you already accepted it, sign in. Otherwise ask your administrator for a new link.",
                            Some(ConfirmationCompletion::UnusableToken),
                        ),
                        ConfirmationFailure::Unconfirmed => (
                            "acceptInvite.unconfirmed",
                            "We could not confirm whether your invitation was accepted. Try signing in with the password you just chose. If that does not work, contact your administrator.",
                            Some(ConfirmationCompletion::Unconfirmed),
                        ),
                        ConfirmationFailure::RateLimited => (
                            "acceptInvite.rateLimited",
                            "Too many requests. Wait before trying again.",
                            None,
                        ),
                        _ => (
                            "acceptInvite.rejected",
                            "The invitation request was rejected. Check the workspace and password requirements, then try again.",
                            None,
                        ),
                    };
                    set_form_state.set(FormState::with_form_error(t_local(key, fallback)));
                    let Some(terminal) = terminal else { return };
                    terminal
                }
            };
            set_completed.set(Some(terminal));
            set_token.set(String::new());
            set_password.set(String::new());
            set_confirm_password.set(String::new());
            set_name.set(String::new());
            clear_finished_confirmation_link(&original_token);
        });
    };

    view! {
        <section class="grid min-h-screen grid-cols-1 lg:grid-cols-[1.2fr_1fr]">
            <aside class="flex flex-col justify-center gap-6 bg-primary p-12 text-primary-foreground lg:p-16">
                <span class="inline-flex w-fit items-center rounded-full bg-primary-foreground/10 px-3 py-1 text-xs font-semibold text-primary-foreground/80">
                    {t_local("acceptInvite.badge", "Invitation")}
                </span>
                <h1 class="text-4xl font-semibold">
                    {t_local("acceptInvite.heroTitle", "Join your workspace")}
                </h1>
                <p class="text-lg text-primary-foreground/80">
                    {t_local(
                        "acceptInvite.heroSubtitle",
                        "You were invited to a RusTok workspace. Choose a password to activate your account.",
                    )}
                </p>
            </aside>
            <div class="flex flex-col justify-center gap-7 bg-background p-12 lg:p-20">
                <div class="flex flex-col gap-5 rounded-xl border border-border bg-card p-8 shadow-md">
                    <div>
                        <h2 class="text-2xl font-semibold text-card-foreground">
                            {t_local("acceptInvite.title", "Accept invitation")}
                        </h2>
                        <p class="text-muted-foreground">
                            {t_local(
                                "acceptInvite.subtitle",
                                "This invite link works once. Set your password to continue.",
                            )}
                        </p>
                    </div>
                    <div class="flex items-center justify-between gap-3 text-sm text-muted-foreground">
                        <span>{t_local("acceptInvite.languageLabel", "Language")}</span>
                        {language_toggle()}
                    </div>

                    <Show when=move || form_state.get().form_error.is_some()>
                        <div role="alert" class="rounded-md bg-destructive/10 border border-destructive/20 px-4 py-2 text-sm text-destructive">
                            {move || form_state.get().form_error.unwrap_or_default()}
                        </div>
                    </Show>
                    <Show when=move || matches!(completed.get(), Some(ConfirmationCompletion::Confirmed))>
                        <p role="status" class="rounded-md bg-primary/10 px-4 py-2 text-sm text-foreground">
                            {t_local(
                                "acceptInvite.acceptedNotice",
                                "Invitation accepted. If email verification is required, confirm your address before signing in.",
                            )}
                        </p>
                        {move || verification_href.get().map(|href| view! {
                            <a class="text-primary underline underline-offset-4" href=href rel="external noreferrer">
                                {t_local("acceptInvite.verifyEmail", "Verify email")}
                            </a>
                        })}
                    </Show>
                    <Show when=move || completed.get().is_none() && token.get().trim().is_empty()>
                        <p role="alert" class="rounded-md bg-destructive/10 px-4 py-2 text-sm text-destructive">
                            {t_local(
                                "acceptInvite.missingToken",
                                "This invitation link is incomplete. Ask your administrator for a new link.",
                            )}
                        </p>
                    </Show>
                    <Show when=move || completed.get().is_none() && !token.get().trim().is_empty()>
                        <form method="post" on:submit=on_submit>
                            <fieldset disabled=move || form_state.get().is_submitting class="grid gap-4">
                                <div class="grid gap-2">
                                    <Label r#for="invite-workspace">{t_local("acceptInvite.tenantLabel", "Workspace")}</Label>
                                    <Input id="invite-workspace" value=tenant set_value=set_tenant placeholder="workspace-slug" required=true render_value=true />
                                </div>
                                <div class="grid gap-2">
                                    <Label r#for="invite-name">{t_local("acceptInvite.nameLabel", "Full name (optional)")}</Label>
                                    <Input id="invite-name" value=name set_value=set_name placeholder="Jane Doe" />
                                </div>
                                <div class="grid gap-2">
                                    <Label r#for="invite-password">{t_local("acceptInvite.passwordLabel", "Password")}</Label>
                                    <Input id="invite-password" value=password set_value=set_password r#type="password" required=true />
                                </div>
                                <div class="grid gap-2">
                                    <Label r#for="invite-confirmation">{t_local("acceptInvite.confirmLabel", "Confirm password")}</Label>
                                    <Input id="invite-confirmation" value=confirm_password set_value=set_confirm_password r#type="password" required=true />
                                </div>
                                <Button r#type="submit" disabled=move || form_state.get().is_submitting>
                                    {move || if form_state.get().is_submitting {
                                        t_local("acceptInvite.submitting", "Activating...")
                                    } else {
                                        t_local("acceptInvite.submit", "Activate account")
                                    }}
                                </Button>
                            </fieldset>
                        </form>
                    </Show>
                    <a class="text-primary underline underline-offset-4" href="/login" rel="external noreferrer">
                        {t_local("acceptInvite.goLogin", "Go to sign in")}
                    </a>
                </div>
            </div>
        </section>
    }
}
