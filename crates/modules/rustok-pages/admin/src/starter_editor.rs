//! An isolated, explicit-save Fly workspace for a tenant starter, never a Pages draft session.

use fly::{GrapesJsCodec, ProjectDocument};
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_ui_routing::use_route_query_value;
use rustok_auth_ui::ui::leptos::hooks::{use_current_user, use_tenant, use_token};
use rustok_ui_core::{UiCspNonce, UiRouteContext, encode_ui_query_pairs};
use rustok_ui_leptos::{Button, ButtonVariant, Input, Textarea};

use crate::{
    access::effective_permissions_grant,
    core::{starter_blueprint_json, starter_body_is_dirty},
    i18n::t,
    transport,
};

const KEY: &str = "pages_starter_key";
const REVISION: &str = "pages_starter_revision";
const LOCALE: &str = "pages_starter_locale";
const LATEST: &str = "latest";
const RECOVERY: &str = "pages_starter_recovery";

pub(crate) fn recovery_href(base: &str) -> String {
    format!("{base}?{RECOVERY}=1")
}

fn comparison_href(base: &str, key: &str, locale: &str) -> String {
    format!(
        "{base}?{}",
        encode_ui_query_pairs(&[(KEY, key), (REVISION, LATEST), (LOCALE, locale)])
    )
}

fn requested_revision(value: String) -> Option<String> {
    (value != LATEST).then_some(value)
}

pub(crate) fn editor_href(base: &str, key: &str, revision: &str) -> String {
    format!(
        "{base}?{}",
        encode_ui_query_pairs(&[(KEY, key), (REVISION, revision)])
    )
}

pub(crate) fn recovered_editor_href(
    base: &str,
    key: &str,
    revision: &str,
    locale: String,
) -> String {
    rustok_ui_core::apply_ui_query_pairs(
        &editor_href(base, key, revision),
        &[(LOCALE, Some(locale))],
    )
}

#[component]
pub(crate) fn StarterEditorRoute(
    default_locale: String,
    starter_generation: RwSignal<u64>,
) -> impl IntoView {
    let key = use_route_query_value(KEY);
    let revision = use_route_query_value(REVISION);
    let locale = use_route_query_value(LOCALE);
    let recovery = use_route_query_value(RECOVERY);
    let user = use_current_user();
    let tenant = use_tenant();
    let owner = Memo::new(move |_| {
        user.get()
            .filter(|viewer| effective_permissions_grant(&viewer.permissions, "pages:manage"))
            .map(|viewer| (viewer.id, tenant.get()))
    });
    let interactive = RwSignal::new(false);
    Effect::new(move |_| interactive.set(true));
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let unsupported = StoredValue::new(t(
        route_context.locale.as_deref(),
        "pages.starter.visualRequiresClient",
        "This workspace needs the interactive Fly client.",
    ));
    let invalid = StoredValue::new(t(
        route_context.locale.as_deref(),
        "pages.starter.selectionError",
        "Starter selection changed. Open the catalog and try again.",
    ));
    let default_locale = StoredValue::new(default_locale);
    move || {
        let key = key.get();
        let revision = revision.get();
        let recover = recovery.with(|value| value.as_deref() == Some("1"));
        if key.is_none() && revision.is_none() {
            if !recover {
                return ().into_any();
            }
            if owner.get().is_none() {
                return view! { <p role="alert">{invalid.get_value()}</p> }.into_any();
            }
            return if interactive.get() {
                view! { <crate::starter_recovery::StarterRecovery
                default_locale=default_locale.get_value() starter_generation /> }
                .into_any()
            } else {
                view! { <p>{unsupported.get_value()}</p> }.into_any()
            };
        }
        // A tenant or actor change invalidates this editor, not just its next save.
        let (Some(key), Some(revision), Some(_)) = (key, revision, owner.get()) else {
            return view! { <p role="alert">{invalid.get_value()}</p> }.into_any();
        };
        if interactive.get() {
            let initial_locale = locale
                .get()
                .and_then(|tag| rustok_ui_i18n::normalize_locale_tag(&tag))
                .unwrap_or_else(|| default_locale.get_value());
            view! { <StarterDocumentEditor starter_key=key initial_revision=requested_revision(revision)
            default_locale=initial_locale starter_generation /> }
            .into_any()
        } else {
            view! { <p>{unsupported.get_value()}</p> }.into_any()
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JsonCopySource {
    Saved,
    Draft,
}

#[component]
fn StarterDocumentEditor(
    starter_key: String,
    initial_revision: Option<String>,
    default_locale: String,
    starter_generation: RwSignal<u64>,
) -> impl IntoView {
    let token = use_token();
    let tenant = use_tenant();
    let user = use_current_user();
    let scope = move || {
        let viewer = user.get_untracked()?;
        effective_permissions_grant(&viewer.permissions, "pages:manage")
            .then(|| (viewer.id, tenant.get_untracked()))
    };
    let context = use_context::<UiRouteContext>().unwrap_or_default();
    let message = |key, fallback| StoredValue::new(t(context.locale.as_deref(), key, fallback));
    let heading = message("pages.starter.visualTitle", "Edit starter content");
    let help = message(
        "pages.starter.visualHelp",
        "Edit the template itself. The preview uses shared sections for the selected language. Existing pages are not changed.",
    );
    let locale_label = message("pages.starter.visualLocale", "Language for shared sections");
    let open_label = message("pages.starter.visualOpen", "Open editor");
    let save_label = message("pages.starter.visualSave", "Save starter content");
    let saved = message("pages.starter.visualSaved", "Starter content saved");
    let failed = message(
        "pages.starter.visualFailed",
        "Save not confirmed. Open the saved version in a new tab to compare without losing these edits.",
    );
    let comparison_label = message(
        "pages.starter.visualCompare",
        "Open saved version in a new tab",
    );
    let comparison_help = message(
        "pages.starter.visualCompareHelp",
        "You are opening the current saved version. This tab will not import or merge edits from the original tab.",
    );
    let compare_mode = initial_revision.is_none();
    let workspace_path = StoredValue::new(context.module_route_base("pages"));
    let unsaved = message("pages.starter.visualUnsaved", "Unsaved changes");
    let show_copy = message("pages.starter.visualShowCopy", "Show draft JSON");
    let show_saved_copy = message(
        "pages.starter.visualShowSavedCopy",
        "Show saved starter JSON",
    );
    let hide_copy = message("pages.starter.visualHideCopy", "Hide draft JSON");
    let hide_saved_copy = message(
        "pages.starter.visualHideSavedCopy",
        "Hide saved starter JSON",
    );
    let saved_json_label = message("pages.starter.visualSavedJson", "Saved starter JSON");
    let draft_label = message("pages.starter.visualDraftJson", "Starter draft JSON");
    let copy_help = message(
        "pages.starter.visualCopyHelp",
        "Select all and copy this JSON somewhere safe before closing or reloading. It contains the starter body, not its catalog settings or the definitions of shared sections.",
    );
    #[cfg(target_arch = "wasm32")]
    let download_label = message("pages.starter.visualDownloadJson", "Download JSON");
    #[cfg(target_arch = "wasm32")]
    let download_failed = message(
        "pages.starter.visualDownloadFailed",
        "Could not prepare the download. You can still copy the JSON below.",
    );
    let saved_copy_help = message(
        "pages.starter.visualSavedCopyHelp",
        "This is the version last opened or saved in this tab, without any unsaved edits.",
    );
    let copy_failed = message(
        "pages.starter.visualCopyFailed",
        "Could not prepare starter JSON.",
    );
    let invalid_locale = message(
        "pages.starter.visualInvalidLocale",
        "Enter a valid language code.",
    );
    let nonce =
        StoredValue::new(use_context::<UiCspNonce>().map(|nonce| nonce.as_str().to_owned()));
    let messages = StoredValue::new(rustok_page_builder_admin::editor::adapter_editor_messages(
        context.locale.as_deref(),
    ));
    let key = StoredValue::new(starter_key);
    let revision = RwSignal::new(initial_revision);
    let locale = RwSignal::new(default_locale);
    let opened = RwSignal::new(None::<(String, ProjectDocument)>);
    let draft = RwSignal::new(None::<ProjectDocument>);
    let saved_document = RwSignal::new(None::<ProjectDocument>);
    let dirty = Memo::new(move |_| {
        draft.with(|draft| {
            saved_document.with(|saved| starter_body_is_dirty(draft.as_ref(), saved.as_ref()))
        })
    });
    #[cfg(target_arch = "wasm32")]
    crate::starter_leave_guard::warn_before_unload(dirty.into());
    let copy_source = RwSignal::new(None::<JsonCopySource>);
    let toggle_copy = move |source| {
        copy_source.update(|current| {
            *current = if *current == Some(source) {
                None
            } else {
                Some(source)
            };
        });
    };
    let close_clean_draft_copy = move || {
        if !dirty.get_untracked() && copy_source.get_untracked() == Some(JsonCopySource::Draft) {
            copy_source.set(None);
        }
    };
    let busy = RwSignal::new(false);
    let feedback = RwSignal::new(None::<(bool, String)>);
    let open = move || {
        if busy.get_untracked() || opened.with_untracked(Option::is_some) {
            return;
        }
        let Some(owner) = scope() else { return };
        let Some(locale) = rustok_ui_i18n::normalize_locale_tag(&locale.get_untracked()) else {
            feedback.set(Some((false, invalid_locale.get_value())));
            return;
        };
        let key = key.get_value();
        let expected = revision.get_untracked();
        let auth = token.get_untracked();
        busy.set(true);
        feedback.set(None);
        spawn_local(async move {
            let result = transport::starter_editor_document(
                auth,
                owner.1.clone(),
                &key,
                expected.as_deref(),
                &locale,
            )
            .await;
            if opened.is_disposed() || scope() != Some(owner) {
                return;
            }
            let result = result
                .map_err(|error| error.to_string())
                .and_then(|snapshot| {
                    GrapesJsCodec::decode_str(&snapshot.content_json)
                        .map(|document| (snapshot.revision, document))
                        .map_err(|error| error.to_string())
                });
            match result {
                Ok((observed, document)) => {
                    revision.set(Some(observed));
                    saved_document.set(Some(document.clone()));
                    draft.set(Some(document.clone()));
                    opened.set(Some((locale, document)));
                }
                Err(error) => feedback.set(Some((false, error))),
            }
            busy.set(false);
        });
    };
    let on_change = Callback::new(move |document: ProjectDocument| {
        // The editor may finish a queued change while a save is in flight.
        // The acknowledgement updates only the snapshot sent with that request.
        draft.set(Some(document));
        close_clean_draft_copy();
        if !busy.get_untracked() {
            feedback.set(None);
        }
    });
    let on_error = Callback::new(move |error: String| feedback.set(Some((false, error))));
    let save = move || {
        if busy.get_untracked() || !dirty.get_untracked() {
            return;
        }
        let Some(owner) = scope() else { return };
        let Some(locale) =
            opened.with_untracked(|session| session.as_ref().map(|(locale, _)| locale.clone()))
        else {
            return;
        };
        let (Some(document), Some(expected)) = (draft.get_untracked(), revision.get_untracked())
        else {
            return;
        };
        let content = match GrapesJsCodec::encode_value(&document)
            .map_err(|error| error.to_string())
            .and_then(|value| serde_json::to_string(&value).map_err(|error| error.to_string()))
        {
            Ok(content) => content,
            Err(error) => {
                feedback.set(Some((false, error)));
                return;
            }
        };
        let key = key.get_value();
        let auth = token.get_untracked();
        busy.set(true);
        feedback.set(None);
        spawn_local(async move {
            let result = transport::save_starter_document(
                auth,
                owner.1.clone(),
                &key,
                &expected,
                &locale,
                content,
            )
            .await;
            if opened.is_disposed() || scope() != Some(owner) {
                return;
            }
            match result {
                Ok(new_revision) => {
                    revision.set(Some(new_revision));
                    saved_document.set(Some(document));
                    close_clean_draft_copy();
                    starter_generation.update(|value| *value = value.wrapping_add(1));
                    feedback.set(Some((true, saved.get_value())));
                }
                Err(error) => {
                    feedback.set(Some((false, format!("{} {}", error, failed.get_value()))))
                }
            }
            busy.set(false);
        });
    };
    view! {
        <section class="space-y-3 rounded-xl border border-border p-4">
            <h2 class="font-semibold">{heading.get_value()}{": "}{key.get_value()}</h2>
            <p class="text-sm">{help.get_value()}</p>
            {compare_mode.then(|| view! { <p class="text-sm">{comparison_help.get_value()}</p> })}
            {move || {
                let active_locale = opened.with(|session| session.as_ref().map(|(locale, _)| locale.clone()))
                    .or_else(|| rustok_ui_i18n::normalize_locale_tag(&locale.get()));
                active_locale.map(|locale| view! {
                    <a class="text-sm underline" target="_blank" rel="noopener noreferrer"
                        href=comparison_href(&workspace_path.get_value(), &key.get_value(), &locale)>
                        {comparison_label.get_value()}
                    </a>
                })
            }}
            <Show when=move || opened.with(Option::is_none)>
                <form class="flex flex-wrap items-end gap-2" on:submit=move |event| {
                    event.prevent_default();
                    open();
                }>
                    <label class="text-sm">{locale_label.get_value()}
                        <Input value=locale.read_only() set_value=locale.write_only()
                            disabled=move || busy.get() required=true />
                    </label>
                    <Button r#type="submit" loading=move || busy.get()>{open_label.get_value()}</Button>
                </form>
            </Show>
            {move || feedback.get().map(|(ok, text)| view! {
                <p role=if ok {"status"} else {"alert"}>{text}</p>
            })}
            {move || opened.get().map(|(locale, document)| view! {
                <div class="space-y-3">
                    <p class="text-sm">{locale_label.get_value()}{": "}{locale}</p>
                    <div class="flex flex-wrap items-center gap-2">
                        <Button variant=ButtonVariant::Default loading=move || busy.get()
                            disabled=move || !dirty.get()
                            on_click=Box::new(save)>{save_label.get_value()}</Button>
                        <Button variant=ButtonVariant::Outline
                            attr:aria-expanded=move || if copy_source.get() == Some(JsonCopySource::Saved) { "true" } else { "false" }
                            on_click=Box::new(move || toggle_copy(JsonCopySource::Saved))>
                            {move || if copy_source.get() == Some(JsonCopySource::Saved) { hide_saved_copy.get_value() } else { show_saved_copy.get_value() }}
                        </Button>
                        <Show when=move || dirty.get()>
                            <span class="text-sm">{unsaved.get_value()}</span>
                            <Button variant=ButtonVariant::Outline
                                attr:aria-expanded=move || if copy_source.get() == Some(JsonCopySource::Draft) { "true" } else { "false" }
                                on_click=Box::new(move || toggle_copy(JsonCopySource::Draft))>
                                {move || if copy_source.get() == Some(JsonCopySource::Draft) { hide_copy.get_value() } else { show_copy.get_value() }}
                            </Button>
                        </Show>
                    </div>
                    {move || {
                        let source = copy_source.get()?;
                        let (document, label) = match source {
                            JsonCopySource::Saved => (saved_document, saved_json_label),
                            JsonCopySource::Draft if dirty.get() => (draft, draft_label),
                            JsonCopySource::Draft => return None,
                        };
                        document.with(|document| document.as_ref().map(starter_blueprint_json)).map(|result| match result {
                            Ok(json) => {
                                #[cfg(target_arch = "wasm32")]
                                let download = crate::starter_json_download::json_download_link(
                                    &json,
                                    crate::core::starter_json_filename(
                                        &key.get_value(),
                                        source == JsonCopySource::Draft,
                                    ),
                                    download_label.get_value(),
                                    download_failed.get_value(),
                                );
                                #[cfg(not(target_arch = "wasm32"))]
                                let download = ();
                                view! {
                                    <div class="space-y-2">
                                        {(source == JsonCopySource::Saved).then(|| view! {
                                            <p class="text-sm">{saved_copy_help.get_value()}</p>
                                        })}
                                        <p class="text-sm">{copy_help.get_value()}</p>
                                        {download}
                                        <Textarea aria_label=label.get_value() default_value=json
                                            rows=8 class="font-mono text-xs" attr:readonly=true />
                                    </div>
                                }.into_any()
                            },
                            Err(_) => view! { <p role="alert">{copy_failed.get_value()}</p> }.into_any(),
                        })
                    }}
                    <fieldset disabled=move || busy.get()>
                        <fly_leptos::FlyEditorWorkspace document instance_id="pages-starter-editor".to_string()
                            on_change on_error messages=messages.get_value()
                            capabilities=fly_ui::CapabilityState {
                                drag_drop: false, clipboard: false, publish: false,
                                ..fly_ui::CapabilityState::full()
                            }
                            csp_nonce=nonce.get_value() />
                    </fieldset>
                </div>
            })}
        </section>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comparison_has_an_explicit_latest_selector_and_preserves_locale() {
        assert_eq!(
            comparison_href("/ru/modules/pages", "my:key", "pt-BR"),
            "/ru/modules/pages?pages_starter_key=my%3Akey&pages_starter_revision=latest&pages_starter_locale=pt-BR"
        );
        assert_eq!(requested_revision("latest".into()), None);
        // An invalid or empty pinned token must not turn into a current-version read.
        assert_eq!(requested_revision("".into()), Some("".into()));
        assert_eq!(requested_revision("LATEST".into()), Some("LATEST".into()));
    }
}
