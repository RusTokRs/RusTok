use leptos::prelude::*;
use rustok_auth_ui::ui::leptos::hooks::use_auth;
use rustok_ui_leptos::{Button, Input};

use crate::{
    core::{SiteLanguageEdit, SiteLanguageSave},
    i18n::t,
    model::{
        ReplaceSiteLanguagesInput, SiteLanguagePolicy, SiteLanguageSaveOutcome, SiteLanguageScope,
    },
    transport::locale_policy::{replace_site_languages, site_languages},
};

#[component]
pub(super) fn LanguagesPanel(locale: Option<String>) -> impl IntoView {
    let auth = use_auth();
    let generation = Memo::new(move |_| {
        let scope = auth.client_scope();
        scope.is_ready().then_some(scope.generation)
    });
    let refresh = RwSignal::new(0u64);
    let reload = move || refresh.update(|epoch| *epoch = epoch.wrapping_add(1));
    let policy = Resource::new(
        move || (generation.get(), refresh.get()),
        |(generation, epoch)| async move { Some((generation?, epoch, site_languages().await)) },
    );

    let save = RwSignal::new(SiteLanguageSave::Idle);
    let feedback = RwSignal::new(None::<(SiteLanguageScope, String)>);
    let action = Action::new(|command: &ReplaceSiteLanguagesInput| {
        let command = command.clone();
        async move {
            let id = command.idempotency_key;
            (id, replace_site_languages(command).await)
        }
    });
    let editing = RwSignal::new(None::<String>);
    let code = RwSignal::new(String::new());
    let name = RwSignal::new(String::new());
    let native_name = RwSignal::new(String::new());
    let reset_form = move || {
        editing.set(None);
        code.set(String::new());
        name.set(String::new());
        native_name.set(String::new());
    };
    let blocked =
        Signal::derive(move || save.with(|state| !matches!(state, SiteLanguageSave::Idle)));
    let editing_code = Signal::derive(move || blocked.get() || editing.get().is_some());
    let is_current = move |drawn_generation, drawn_epoch| {
        generation.get_untracked() == Some(drawn_generation)
            && refresh.get_untracked() == drawn_epoch
    };
    let submit = move |drawn_generation, drawn_epoch, snapshot: &SiteLanguagePolicy, edit| {
        if !is_current(drawn_generation, drawn_epoch) {
            return;
        }
        if let Some(command) = save
            .try_update(|state| state.start(snapshot, edit))
            .flatten()
        {
            feedback.set(None);
            action.dispatch(command);
        }
    };

    Effect::new(move |_| {
        let key = (generation.get(), refresh.get());
        if let Some((drawn_generation, drawn_epoch, Ok(snapshot))) = policy.get().flatten()
            && key == (Some(drawn_generation), drawn_epoch)
        {
            // A token refresh may keep the same server session. Reconcile only
            // against a fresh, authenticated snapshot, never a route slug.
            save.update(|state| state.retain_for(snapshot.scope, snapshot.can_manage));
        }
    });
    Effect::new(move |_| {
        generation.track();
        reset_form();
    });
    Effect::new(move |_| {
        let Some((id, result)) = action.value().get() else {
            return;
        };
        let Some(scope) = save
            .try_update(|state| state.finish(id, result.is_ok()))
            .flatten()
        else {
            return;
        };
        match result {
            Ok(SiteLanguageSaveOutcome::Saved) => {
                reset_form();
                reload();
            }
            Ok(SiteLanguageSaveOutcome::Rejected(message)) => {
                feedback.set(Some((scope, message)));
                reload();
            }
            Err(_) => {} // Keep the exact command for an explicit retry or discard.
        }
    });
    let text = |key, fallback| t(locale.as_deref(), key, fallback);
    let title = text("tenant.languages.title", "Tenant languages");
    let primary = text("tenant.languages.default", "Default");
    let disabled = text("tenant.languages.disabled", "Disabled");
    let make_default = text("tenant.languages.makeDefault", "Make default");
    let enable = text("tenant.languages.enable", "Enable");
    let disable = text("tenant.languages.disable", "Disable");
    let language_code = text("tenant.languages.code", "Language code");
    let language_name = text("tenant.languages.name", "Name");
    let language_native_name = text("tenant.languages.nativeName", "Name in this language");
    let add_language = text("tenant.languages.add", "Add language");
    let edit_language = text("tenant.languages.edit", "Edit names");
    let save_language = text("tenant.languages.save", "Save names");
    let cancel_edit = text("tenant.languages.cancel", "Cancel");
    let save_unknown = text(
        "tenant.languages.saveUnknown",
        "The save could not be confirmed. Retry the same request, or reload to check the current languages.",
    );
    let retry_save = text("tenant.languages.retrySave", "Retry save");
    let reload_languages = text("tenant.languages.reload", "Reload languages");
    let recovery_copy = StoredValue::new((save_unknown, retry_save, reload_languages));

    view! {
        <section class="rounded-2xl border border-border bg-card p-6 shadow-sm">
            <h2 class="text-lg font-semibold">{title}</h2>
            <Suspense fallback=|| ()>
                {move || policy.get().flatten().filter(|(drawn_generation, drawn_epoch, _)| {
                    generation.get() == Some(*drawn_generation) && refresh.get() == *drawn_epoch
                }).map(|(drawn_generation, drawn_epoch, result)| match result {
                    Err(err) => view! { <p role="alert">{err.to_string()}</p> }.into_any(),
                    Ok(snapshot) => {
                        let can_manage = snapshot.can_manage;
                        let scope = snapshot.scope;
                        let snapshot = std::sync::Arc::new(snapshot);
                        let form_snapshot = snapshot.clone();
                        let form_add = add_language.clone();
                        let form_save = save_language.clone();
                        let cancel_label = cancel_edit.clone();
                        let rows = snapshot.languages.iter().map(|language| {
                            let toggle_label = if language.is_enabled { disable.clone() } else { enable.clone() };
                            let default_source = snapshot.clone();
                            let default_code = language.locale.clone();
                            let toggle_source = snapshot.clone();
                            let toggle_code = language.locale.clone();
                            let edit_entry = language.clone();
                            let row_edit = edit_language.clone();
                            let row_make_default = make_default.clone();
                            view! {
                                <li class="flex flex-wrap items-center gap-3" data-site-locale=language.locale.clone()>
                                    <span>{format!("{} · {}", language.native_name, language.locale)}</span>
                                    {language.is_default.then(|| view! { <span>{primary.clone()}</span> })}
                                    {(!language.is_enabled).then(|| view! { <span>{disabled.clone()}</span> })}
                                    {can_manage.then(|| view! {
                                        <Button
                                            disabled=blocked
                                            on_click=Box::new(move || {
                                                if !is_current(drawn_generation, drawn_epoch) || blocked.get_untracked() {
                                                    return;
                                                }
                                                editing.set(Some(edit_entry.locale.clone()));
                                                code.set(edit_entry.locale.clone());
                                                name.set(edit_entry.name.clone());
                                                native_name.set(edit_entry.native_name.clone());
                                            })
                                        >{row_edit}</Button>
                                    })}
                                    {(can_manage && language.is_enabled && !language.is_default).then(|| view! {
                                        <Button
                                            disabled=blocked
                                            on_click=Box::new(move || {
                                                submit(drawn_generation, drawn_epoch, &default_source,
                                                    SiteLanguageEdit::MakeDefault(default_code.clone()));
                                            })
                                        >{row_make_default}</Button>
                                    })}
                                    {(can_manage && !language.is_default).then(|| view! {
                                        <Button
                                            disabled=blocked
                                            on_click=Box::new(move || {
                                                submit(drawn_generation, drawn_epoch, &toggle_source,
                                                    SiteLanguageEdit::Toggle(toggle_code.clone()));
                                            })
                                        >{toggle_label}</Button>
                                    })}
                                </li>
                            }
                        }).collect_view();
                        view! {
                            <div aria-live="polite">
                                {move || feedback.get().filter(|(owner, _)| *owner == scope).map(|(_, message)| message)}
                                <Show when=move || can_manage && save.with(|state| state.is_unconfirmed(scope))>
                                    <p>{move || recovery_copy.with_value(|copy| copy.0.clone())}</p>
                                    <Button on_click=Box::new(move || {
                                        if is_current(drawn_generation, drawn_epoch)
                                            && let Some(command) = save.try_update(|state| state.retry(scope)).flatten()
                                        {
                                            action.dispatch(command);
                                        }
                                    })>{move || recovery_copy.with_value(|copy| copy.1.clone())}</Button>
                                    <Button on_click=Box::new(move || {
                                        if is_current(drawn_generation, drawn_epoch)
                                            && save.try_update(|state| state.discard(scope)) == Some(true)
                                        {
                                            reset_form();
                                            reload();
                                        }
                                    })>{move || recovery_copy.with_value(|copy| copy.2.clone())}</Button>
                                </Show>
                            </div>
                            <ul class="my-4 space-y-2">{rows}</ul>
                            {can_manage.then(|| view! {
                                <form class="flex flex-wrap items-end gap-3" on:submit=move |event| {
                                    event.prevent_default();
                                    let name = name.get_untracked();
                                    let native_name = native_name.get_untracked();
                                    let edit = match editing.get_untracked() {
                                        Some(locale) => SiteLanguageEdit::Rename { locale, name, native_name },
                                        None => SiteLanguageEdit::Add { locale: code.get_untracked(), name, native_name },
                                    };
                                    submit(drawn_generation, drawn_epoch, &form_snapshot, edit);
                                }>
                                    <label class="grid gap-1">{language_code.clone()}
                                        <Input required=true placeholder="fr" disabled=editing_code
                                            value=code.read_only() set_value=code.write_only() />
                                    </label>
                                    <label class="grid gap-1">{language_name.clone()}
                                        <Input required=true disabled=blocked value=name.read_only() set_value=name.write_only() />
                                    </label>
                                    <label class="grid gap-1">{language_native_name.clone()}
                                        <Input required=true disabled=blocked value=native_name.read_only() set_value=native_name.write_only() />
                                    </label>
                                    <Button r#type="submit" disabled=blocked>
                                        {move || if editing.get().is_some() { form_save.clone() } else { form_add.clone() }}
                                    </Button>
                                    {move || editing.get().is_some().then({
                                        let label = cancel_label.clone();
                                        move || view! {
                                            <Button
                                                disabled=blocked
                                                on_click=Box::new(move || {
                                                    if is_current(drawn_generation, drawn_epoch) && !blocked.get_untracked() {
                                                        reset_form();
                                                    }
                                                })
                                            >{label}</Button>
                                        }
                                    })}
                                </form>
                            })}
                        }.into_any()
                    }
                })}
            </Suspense>
        </section>
    }
}
