use leptos::prelude::*;
use rustok_auth_ui::ui::leptos::hooks::{use_tenant, use_token};

use crate::{
    i18n::t,
    transport::locale_policy::{
        ReplaceSiteLanguagesInput, SiteLanguage, replace_site_languages, site_languages,
    },
};

#[component]
pub(super) fn LanguagesPanel(locale: Option<String>) -> impl IntoView {
    let token = use_token();
    let tenant = use_tenant();
    let policy = Resource::new(move || (token.get(), tenant.get()), |_| site_languages());
    let action =
        Action::new(|input: &ReplaceSiteLanguagesInput| replace_site_languages(input.clone()));
    let editing = RwSignal::new(None::<String>);
    let code = RwSignal::new(String::new());
    let name = RwSignal::new(String::new());
    let native_name = RwSignal::new(String::new());

    Effect::new(move |_| {
        if let Some(result) = action.value().get() {
            if result.is_ok() {
                editing.set(None);
                code.set(String::new());
                name.set(String::new());
                native_name.set(String::new());
            }
            // Refresh failed saves too: a competing administrator may have
            // advanced the revision, or the response may have been lost.
            policy.refetch();
        }
    });
    let text = |key, fallback| t(locale.as_deref(), key, fallback);
    let title = text("tenant.languages.title", "Site languages");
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

    view! {
        <section class="rounded-2xl border border-border bg-card p-6 shadow-sm">
            <h2 class="text-lg font-semibold">{title}</h2>
            <div aria-live="polite">
                {move || action.value().get().and_then(Result::err).map(|err| err.to_string())}
            </div>
            <Suspense fallback=|| ()>
                {move || policy.get().map(|result| match result {
                    Err(err) => view! { <p role="alert">{err.to_string()}</p> }.into_any(),
                    Ok(snapshot) => {
                        let revision = snapshot.revision;
                        let can_manage = snapshot.can_manage;
                        let all = std::sync::Arc::new(snapshot.languages);
                        let form_languages = all.clone();
                        let form_add = add_language.clone();
                        let form_save = save_language.clone();
                        let rows = all.iter().cloned().map(|language| {
                            let toggle_label = if language.is_enabled { disable.clone() } else { enable.clone() };
                            let default_source = all.clone();
                            let default_code = language.locale.clone();
                            let toggle_source = all.clone();
                            let toggle_code = language.locale.clone();
                            let edit_entry = language.clone();
                            view! {
                                <li class="flex flex-wrap items-center gap-3">
                                    <span>{format!("{} · {}", language.native_name, language.locale)}</span>
                                    {language.is_default.then(|| primary.clone())}
                                    {(!language.is_enabled).then(|| disabled.clone())}
                                    {can_manage.then(|| view! {
                                        <button type="button" class="rounded border px-3 py-1"
                                            disabled=move || action.pending().get()
                                            on:click=move |_| {
                                                editing.set(Some(edit_entry.locale.clone()));
                                                code.set(edit_entry.locale.clone());
                                                name.set(edit_entry.name.clone());
                                                native_name.set(edit_entry.native_name.clone());
                                            }
                                        >{edit_language.clone()}</button>
                                    })}
                                    {(can_manage && language.is_enabled && !language.is_default).then(|| view! {
                                        <button type="button" class="rounded border px-3 py-1"
                                            disabled=move || action.pending().get()
                                            on:click=move |_| {
                                                if action.pending().get_untracked() { return; }
                                                let mut languages = default_source.as_ref().clone();
                                                for entry in &mut languages {
                                                    entry.is_default = entry.locale == default_code;
                                                }
                                                action.dispatch(command(revision, languages));
                                            }
                                        >{make_default.clone()}</button>
                                    })}
                                    {(can_manage && !language.is_default).then(|| view! {
                                        <button type="button" class="rounded border px-3 py-1"
                                            disabled=move || action.pending().get()
                                            on:click=move |_| {
                                                if action.pending().get_untracked() { return; }
                                                let mut languages = toggle_source.as_ref().clone();
                                                for entry in &mut languages {
                                                    if entry.locale == toggle_code {
                                                        entry.is_enabled = !entry.is_enabled;
                                                    }
                                                    if language.is_enabled
                                                        && entry.fallback_locale.as_deref() == Some(toggle_code.as_str())
                                                    {
                                                        entry.fallback_locale = None;
                                                    }
                                                }
                                                action.dispatch(command(revision, languages));
                                            }
                                        >{toggle_label}</button>
                                    })}
                                </li>
                            }
                        }).collect_view();
                        view! {
                            <ul class="my-4 space-y-2">{rows}</ul>
                            {can_manage.then(|| view! {
                                <form class="flex flex-wrap items-end gap-3" on:submit=move |event| {
                                    event.prevent_default();
                                    if action.pending().get_untracked() {
                                        return;
                                    }
                                    let mut languages = form_languages.as_ref().clone();
                                    let display_name = name.get_untracked().trim().to_string();
                                    let local_name = native_name.get_untracked().trim().to_string();
                                    if let Some(selected) = editing.get_untracked() {
                                        let Some(entry) = languages.iter_mut().find(|entry| entry.locale == selected) else {
                                            policy.refetch();
                                            return;
                                        };
                                        entry.name = display_name;
                                        entry.native_name = local_name;
                                    } else {
                                        languages.push(SiteLanguage {
                                            locale: code.get_untracked().trim().to_string(),
                                            name: display_name,
                                            native_name: local_name,
                                            is_default: false,
                                            is_enabled: true,
                                            fallback_locale: None,
                                        });
                                    }
                                    action.dispatch(command(revision, languages));
                                }>
                                    <label class="grid gap-1">{language_code.clone()}
                                        <input required maxlength="32" placeholder="fr" class="rounded border px-2 py-1"
                                            readonly=move || editing.get().is_some() bind:value=code />
                                    </label>
                                    <label class="grid gap-1">{language_name.clone()}
                                        <input required maxlength="50" class="rounded border px-2 py-1" bind:value=name />
                                    </label>
                                    <label class="grid gap-1">{language_native_name.clone()}
                                        <input required maxlength="50" class="rounded border px-2 py-1" bind:value=native_name />
                                    </label>
                                    <button type="submit" class="rounded border px-3 py-1" disabled=move || action.pending().get()>
                                        {move || if editing.get().is_some() { form_save.clone() } else { form_add.clone() }}
                                    </button>
                                    <button type="button" class="rounded border px-3 py-1"
                                        hidden=move || editing.get().is_none()
                                        disabled=move || action.pending().get()
                                        on:click=move |_| {
                                            editing.set(None);
                                            code.set(String::new());
                                            name.set(String::new());
                                            native_name.set(String::new());
                                        }
                                    >{cancel_edit.clone()}</button>
                                </form>
                            })}
                        }.into_any()
                    }
                })}
            </Suspense>
        </section>
    }
}

fn command(expected_revision: i64, languages: Vec<SiteLanguage>) -> ReplaceSiteLanguagesInput {
    ReplaceSiteLanguagesInput {
        expected_revision,
        languages,
        idempotency_key: uuid::Uuid::new_v4(),
    }
}
