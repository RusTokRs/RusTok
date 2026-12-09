use leptos::prelude::*;
use rustok_auth_ui::ui::leptos::hooks::{use_tenant, use_token};
use rustok_ui_leptos::{Button, Input};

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
    let busy = Signal::derive(move || action.pending().get());
    let editing_names = Signal::derive(move || editing.get().is_some());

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
                        let cancel_label = cancel_edit.clone();
                        let rows = all.iter().map(|language| {
                            let is_enabled = language.is_enabled;
                            let toggle_label = if language.is_enabled { disable.clone() } else { enable.clone() };
                            let default_source = all.clone();
                            let default_code = language.locale.clone();
                            let toggle_source = all.clone();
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
                                            disabled=busy
                                            on_click=Box::new(move || {
                                                editing.set(Some(edit_entry.locale.clone()));
                                                code.set(edit_entry.locale.clone());
                                                name.set(edit_entry.name.clone());
                                                native_name.set(edit_entry.native_name.clone());
                                            })
                                        >{row_edit}</Button>
                                    })}
                                    {(can_manage && language.is_enabled && !language.is_default).then(|| view! {
                                        <Button
                                            disabled=busy
                                            on_click=Box::new(move || {
                                                if action.pending().get_untracked() { return; }
                                                let mut languages = default_source.as_ref().clone();
                                                for entry in &mut languages {
                                                    entry.is_default = entry.locale == default_code;
                                                }
                                                action.dispatch(command(revision, languages));
                                            })
                                        >{row_make_default}</Button>
                                    })}
                                    {(can_manage && !language.is_default).then(|| view! {
                                        <Button
                                            disabled=busy
                                            on_click=Box::new(move || {
                                                if action.pending().get_untracked() { return; }
                                                let mut languages = toggle_source.as_ref().clone();
                                                for entry in &mut languages {
                                                    if entry.locale == toggle_code {
                                                        entry.is_enabled = !entry.is_enabled;
                                                    }
                                                    if is_enabled
                                                        && entry.fallback_locale.as_deref() == Some(toggle_code.as_str())
                                                    {
                                                        entry.fallback_locale = None;
                                                    }
                                                }
                                                action.dispatch(command(revision, languages));
                                            })
                                        >{toggle_label}</Button>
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
                                        <Input required=true placeholder="fr" disabled=editing_names
                                            value=code.read_only() set_value=code.write_only() />
                                    </label>
                                    <label class="grid gap-1">{language_name.clone()}
                                        <Input required=true value=name.read_only() set_value=name.write_only() />
                                    </label>
                                    <label class="grid gap-1">{language_native_name.clone()}
                                        <Input required=true value=native_name.read_only() set_value=native_name.write_only() />
                                    </label>
                                    <Button r#type="submit" disabled=busy>
                                        {move || if editing.get().is_some() { form_save.clone() } else { form_add.clone() }}
                                    </Button>
                                    {move || editing.get().is_some().then({
                                        let label = cancel_label.clone();
                                        move || view! {
                                            <Button
                                                disabled=busy
                                                on_click=Box::new(move || {
                                                    editing.set(None);
                                                    code.set(String::new());
                                                    name.set(String::new());
                                                    native_name.set(String::new());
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

fn command(expected_revision: i64, languages: Vec<SiteLanguage>) -> ReplaceSiteLanguagesInput {
    ReplaceSiteLanguagesInput {
        expected_revision,
        languages,
        idempotency_key: uuid::Uuid::new_v4(),
    }
}
