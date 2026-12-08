//! Offers create-only recovery of a previously copied Fly starter body.

use leptos::prelude::*;
use leptos::task::spawn_local;
use rustok_auth_ui::ui::leptos::hooks::{use_current_user, use_tenant, use_token};
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{Button, Input, Textarea};

use crate::{
    access::effective_permissions_grant, i18n::t, model::StarterRecoveryInput,
    starter_editor::recovered_editor_href, transport,
};

#[component]
pub(crate) fn StarterRecovery(
    default_locale: String,
    starter_generation: RwSignal<u64>,
) -> impl IntoView {
    let token = use_token();
    let user = use_current_user();
    let tenant = use_tenant();
    let owner = move || {
        user.get_untracked()
            .filter(|viewer| effective_permissions_grant(&viewer.permissions, "pages:manage"))
            .map(|viewer| (viewer.id, tenant.get_untracked()))
    };
    let context = use_context::<UiRouteContext>().unwrap_or_default();
    let path = StoredValue::new(context.module_route_base("pages"));
    let message = |key, fallback| StoredValue::new(t(context.locale.as_deref(), key, fallback));
    let title = message("pages.starter.recoveryTitle", "Recover starter from JSON");
    let help = message(
        "pages.starter.recoveryHelp",
        "Choose a JSON file exported from Fly, or paste its text (up to 1 MiB). This creates a separate starter at an unused key. Catalog settings are not copied.",
    );
    let key_label = message("pages.starter.key", "New starter key");
    let name_label = message("pages.starter.name", "Starter name");
    let category_label = message("pages.starter.category", "Category");
    let locale_label = message("pages.starter.visualLocale", "Language for shared sections");
    let json_label = message("pages.starter.visualDraftJson", "Starter draft JSON");
    let submit_label = message("pages.starter.recoverySubmit", "Create separate starter");
    let open_label = message(
        "pages.starter.recoveryOpen",
        "Open recovered starter in Fly",
    );
    let uncertain = message(
        "pages.starter.recoveryFailed",
        "Creation was not confirmed. Check the catalog before retrying.",
    );
    let key = RwSignal::new(String::new());
    let name = RwSignal::new(String::new());
    let category = RwSignal::new("custom".to_string());
    let locale = RwSignal::new(default_locale);
    let json = RwSignal::new(String::new());
    #[cfg(target_arch = "wasm32")]
    crate::starter_leave_guard::warn_before_unload(Signal::derive(move || {
        json.with(|value| !value.trim().is_empty())
    }));
    let reading = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let failure = RwSignal::new(None::<String>);
    let created = RwSignal::new(None::<String>);

    #[cfg(target_arch = "wasm32")]
    let file_input = {
        use crate::core::StarterRecoveryFileError::*;
        use crate::starter_json_file::{read_starter_json_file, selected_file};
        use rustok_forms_leptos::FormFileInput;

        let label = message("pages.starter.recoveryFile", "Choose JSON file");
        let hint = message(
            "pages.starter.recoveryFileHint",
            "A valid file replaces the text below. Nothing is sent until you create the starter.",
        );
        let loading = message("pages.starter.recoveryFileLoading", "Reading JSON file…");
        let loaded = message(
            "pages.starter.recoveryFileLoaded",
            "File read. Review the JSON before creating the starter.",
        );
        let too_large = message(
            "pages.starter.recoveryFileTooLarge",
            "Choose a file up to 1 MiB.",
        );
        let invalid_utf8 = message(
            "pages.starter.recoveryFileUtf8",
            "Choose a UTF-8 encoded JSON file.",
        );
        let invalid_json = message(
            "pages.starter.recoveryFileInvalid",
            "The file must contain one valid JSON object.",
        );
        let read_failed = message(
            "pages.starter.recoveryFileFailed",
            "Could not read the file. The previous text is unchanged.",
        );
        let status = RwSignal::new(false);
        let on_change = Callback::new(move |event| {
            let Some(file) = selected_file(event) else {
                return;
            };
            if busy.get_untracked()
                || reading.get_untracked()
                || created.with_untracked(Option::is_some)
            {
                return;
            }
            let Some(context) = owner() else { return };
            failure.set(None);
            status.set(false);
            reading.set(true);
            spawn_local(async move {
                let result = read_starter_json_file(file).await;
                if created.is_disposed() || owner() != Some(context) {
                    return;
                }
                match result {
                    Ok(text) => {
                        json.set(text);
                        status.set(true);
                    }
                    Err(error) => failure.set(Some(match error {
                        TooLarge => too_large.get_value(),
                        NotUtf8 => invalid_utf8.get_value(),
                        NotJsonObject => invalid_json.get_value(),
                        ReadFailed => read_failed.get_value(),
                    })),
                }
                reading.set(false);
            });
        });
        move || {
            view! {
                <div class="space-y-1">
                    <label for="pages-starter-recovery-json-file" class="block text-sm">{label.get_value()}</label>
                    <FormFileInput id="pages-starter-recovery-json-file" accept=".json,application/json"
                        disabled=Signal::derive(move || busy.get() || reading.get()) on_change />
                    <p id="pages-starter-recovery-json-file-description" class="text-sm">{hint.get_value()}</p>
                    {move || if reading.get() { Some(loading.get_value()) }
                        else if status.get() && !busy.get() && failure.with(Option::is_none) { Some(loaded.get_value()) }
                        else { None }.map(|message| view! { <p role="status" class="text-sm">{message}</p> })}
                </div>
            }
        }
    };
    #[cfg(not(target_arch = "wasm32"))]
    let file_input = || ();

    view! {
        <section class="space-y-3 rounded-xl border border-border p-4">
            <h2 class="font-semibold">{title.get_value()}</h2>
            <p class="text-sm">{help.get_value()}</p>
            <Show when=move || created.with(Option::is_none)>
                <form class="space-y-3" on:submit=move |event| {
                    event.prevent_default();
                    if busy.get_untracked() || reading.get_untracked() || created.with_untracked(Option::is_some) {
                        return;
                    }
                    let Some(context) = owner() else { return };
                    let input = StarterRecoveryInput {
                        key: key.get_untracked(), name: name.get_untracked(),
                        category: category.get_untracked(), locale: locale.get_untracked(),
                        content_json: json.get_untracked(),
                    };
                    let launch_locale = input.locale.clone();
                    let auth = token.get_untracked();
                    failure.set(None);
                    busy.set(true);
                    spawn_local(async move {
                        let result = transport::recover_starter(auth, context.1.clone(), input).await;
                        if created.is_disposed() || owner() != Some(context) {
                            return;
                        }
                        match result {
                            Ok((key, revision)) => {
                                json.set(String::new());
                                created.set(Some(recovered_editor_href(&path.get_value(), &key, &revision, launch_locale)));
                                starter_generation.update(|value| *value = value.wrapping_add(1));
                            }
                            Err(error) => failure.set(Some(format!("{error} {}", uncertain.get_value()))),
                        }
                        busy.set(false);
                    });
                }>
                    <fieldset disabled=move || busy.get() || reading.get() class="space-y-2">
                        <label class="block text-sm">{key_label.get_value()}
                            <Input value=key.read_only() set_value=key.write_only() required=true />
                        </label>
                        <label class="block text-sm">{name_label.get_value()}
                            <Input value=name.read_only() set_value=name.write_only() required=true />
                        </label>
                        <label class="block text-sm">{category_label.get_value()}
                            <Input value=category.read_only() set_value=category.write_only() required=true />
                        </label>
                        <label class="block text-sm">{locale_label.get_value()}
                            <Input value=locale.read_only() set_value=locale.write_only() required=true />
                        </label>
                        {file_input()}
                        <label class="block text-sm">{json_label.get_value()}
                            <Textarea value=json.read_only() set_value=json.write_only() rows=8
                                class="font-mono text-xs" required=true />
                        </label>
                    </fieldset>
                    <Button r#type="submit" loading=move || busy.get() disabled=move || reading.get()>{submit_label.get_value()}</Button>
                </form>
            </Show>
            {move || failure.get().map(|message| view! { <p role="alert">{message}</p> })}
            {move || created.get().map(|href| view! {
                <p role="status"><a href=href class="text-sm underline">{open_label.get_value()}</a></p>
            })}
        </section>
    }
}
