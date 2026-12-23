use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::i18n::t;
use crate::transport::{
    ForumAuth,
    topic_cover::{TopicCoverEditorState, load_cover_editor, save_cover},
};

#[component]
pub(super) fn TopicCoverEditor(
    topic_id: String,
    topic_locale: String,
    locale: Option<String>,
    on_cover_change: Callback<Option<String>>,
) -> impl IntoView {
    let scope = expect_context::<ForumAuth>();
    let target = StoredValue::new((topic_id, topic_locale));
    let open = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let issue = RwSignal::new(false);
    let upload_notice = RwSignal::new(None::<(bool, String)>);
    let pending_upload = RwSignal::new(None::<String>);
    let state = RwSignal::new(None::<TopicCoverEditorState>);
    let selected = RwSignal::new(String::new());
    let edit_label = t(locale.as_deref(), "forum.cover.edit", "Edit topic cover");
    let image_label = StoredValue::new(t(locale.as_deref(), "forum.cover.image", "Image"));
    let none_label = StoredValue::new(t(locale.as_deref(), "forum.cover.none", "No cover"));
    let current_label =
        StoredValue::new(t(locale.as_deref(), "forum.cover.current", "Current cover"));
    let save_label = StoredValue::new(t(locale.as_deref(), "forum.cover.save", "Save cover"));
    let reload_label = StoredValue::new(t(
        locale.as_deref(),
        "forum.cover.reload",
        "Reload cover editor",
    ));
    let loading_label = StoredValue::new(t(locale.as_deref(), "forum.cover.loading", "Loading…"));
    let issue_label = StoredValue::new(t(
        locale.as_deref(),
        "forum.cover.unavailable",
        "Cover unavailable or changed. Reload before trying again.",
    ));
    let upload_label = StoredValue::new(t(
        locale.as_deref(),
        "forum.cover.upload",
        "Upload an image",
    ));
    let upload_hint = StoredValue::new(t(
        locale.as_deref(),
        "forum.cover.uploadHint",
        "PNG, JPEG or WebP up to 2 MiB. Media create permission is required.",
    ));
    let upload_saved = StoredValue::new(t(
        locale.as_deref(),
        "forum.cover.uploaded",
        "Image uploaded and selected. Save the cover to apply it.",
    ));
    let upload_pending = StoredValue::new(t(
        locale.as_deref(),
        "forum.cover.uploadPending",
        "Image uploaded but not ready yet. Reload the editor to check again.",
    ));
    #[cfg(target_arch = "wasm32")]
    let upload_failed = StoredValue::new(t(
        locale.as_deref(),
        "forum.cover.uploadFailed",
        "Could not confirm the image upload. Reload before trying again.",
    ));
    let load = Callback::new(move |()| {
        if !scope.can_write() || busy.get_untracked() {
            return;
        }
        busy.set(true);
        issue.set(false);
        upload_notice.set(None);
        state.set(None);
        let (topic_id, locale) = target.get_value();
        spawn_local(async move {
            let result = load_cover_editor(scope, topic_id, locale).await;
            if !scope.current() {
                return;
            }
            if let Ok(editor) = result {
                let Some(pending_id) = pending_upload.try_get_untracked() else {
                    return;
                };
                let eligible = pending_id.as_ref().is_some_and(|id| {
                    editor.can_choose && editor.choices.iter().any(|choice| &choice.id == id)
                });
                let chosen = if eligible {
                    pending_id.clone().unwrap_or_default()
                } else {
                    editor.cover.media_id.clone().unwrap_or_default()
                };
                if pending_id.is_some() {
                    let label = if eligible {
                        upload_saved.get_value()
                    } else {
                        upload_pending.get_value()
                    };
                    let _ = upload_notice.try_set(Some((eligible, label)));
                }
                on_cover_change.run(editor.cover.cover_url.clone());
                let _ = selected.try_set(chosen);
                let _ = state.try_set(Some(editor));
            } else {
                let _ = issue.try_set(true);
            }
            let _ = busy.try_set(false);
        });
    });
    let save = move |_| {
        if !scope.can_write() || busy.get_untracked() || issue.get_untracked() {
            return;
        }
        let Some(editor) = state.get_untracked() else {
            return;
        };
        let selected_id = selected.get_untracked();
        let media_id = (!selected_id.is_empty()).then_some(selected_id);
        if media_id == editor.cover.media_id {
            return;
        }
        busy.set(true);
        let (topic_id, locale) = target.get_value();
        spawn_local(async move {
            let result = save_cover(scope, topic_id, locale, editor.cover, media_id).await;
            if !scope.current() {
                return;
            }
            match result {
                Ok(cover) => {
                    let _ = upload_notice.try_set(None);
                    let _ = pending_upload.try_set(None);
                    on_cover_change.run(cover.cover_url.clone());
                    let _ = selected.try_set(cover.media_id.clone().unwrap_or_default());
                    let _ = state.try_update(|editor| {
                        if let Some(editor) = editor {
                            editor.cover = cover;
                        }
                    });
                }
                Err(_) => {
                    let _ = issue.try_set(true);
                }
            }
            let _ = busy.try_set(false);
        });
    };

    #[cfg(target_arch = "wasm32")]
    let on_upload = move |event: leptos::ev::Event| {
        use crate::transport::cover_upload::{CoverUploadError, upload_cover_image};
        use leptos::wasm_bindgen::JsCast;

        if !scope.can_write()
            || busy.get_untracked()
            || issue.get_untracked()
            || !state
                .get_untracked()
                .is_some_and(|editor| editor.can_choose)
        {
            return;
        }
        let Some(input) = event
            .target()
            .and_then(|target| target.dyn_into::<web_sys::HtmlInputElement>().ok())
        else {
            return;
        };
        let Some(file) = input.files().and_then(|files| files.get(0)) else {
            return;
        };
        input.set_value("");
        let Ok((Some(token), Some(tenant))) = scope.credentials() else {
            upload_notice.set(Some((false, upload_failed.get_value())));
            return;
        };
        busy.set(true);
        upload_notice.set(None);
        pending_upload.set(None);
        let (topic_id, locale) = target.get_value();
        spawn_local(async move {
            if !scope.current() {
                return;
            }
            let result = upload_cover_image(file, &token, &tenant).await;
            if !scope.current() || pending_upload.try_get_untracked().is_none() {
                return;
            }
            match result {
                Ok(uploaded_id) => {
                    let _ = pending_upload.try_set(Some(uploaded_id.clone()));
                    let read = load_cover_editor(scope, topic_id, locale).await;
                    if !scope.current() || pending_upload.try_get_untracked().is_none() {
                        return;
                    }
                    if let Ok(editor) = read {
                        let eligible = editor.can_choose
                            && editor.choices.iter().any(|choice| choice.id == uploaded_id);
                        let chosen = if eligible {
                            uploaded_id
                        } else {
                            editor.cover.media_id.clone().unwrap_or_default()
                        };
                        on_cover_change.run(editor.cover.cover_url.clone());
                        let _ = selected.try_set(chosen);
                        let _ = state.try_set(Some(editor));
                        let label = if eligible {
                            upload_saved.get_value()
                        } else {
                            upload_pending.get_value()
                        };
                        let _ = upload_notice.try_set(Some((eligible, label)));
                    } else {
                        let _ = upload_notice.try_set(Some((false, upload_pending.get_value())));
                    }
                }
                Err(CoverUploadError::Invalid) => {
                    let _ = upload_notice.try_set(Some((false, upload_hint.get_value())));
                }
                Err(CoverUploadError::Unconfirmed) => {
                    let _ = upload_notice.try_set(Some((false, upload_failed.get_value())));
                }
            }
            let _ = busy.try_set(false);
        });
    };
    #[cfg(not(target_arch = "wasm32"))]
    let on_upload = |_: leptos::ev::Event| {};

    view! {
        <div class="space-y-2 rounded-xl border border-border p-3">
            <button type="button" aria-expanded=move || open.get()
                disabled=move || busy.get()
                class="text-sm font-semibold hover:underline disabled:opacity-50"
                on:click=move |_| {
                    if busy.get_untracked() {
                        return;
                    }
                    let next = !open.get_untracked();
                    open.set(next);
                    if next && state.get_untracked().is_none() {
                        load.run(());
                    }
                }>{edit_label}</button>
            <Show when=move || open.get()>
                <Show when=move || issue.get()>
                    <p role="alert" class="text-sm text-muted-foreground">{issue_label.get_value()}</p>
                </Show>
                <Show when=move || busy.get()>
                    <p role="status" class="text-sm text-muted-foreground">{loading_label.get_value()}</p>
                </Show>
                <Show when=move || state.get().is_some_and(|editor| editor.can_choose)>
                    <label class="block space-y-1 text-sm">
                        <span>{upload_label.get_value()}</span>
                        <input type="file" accept="image/png,image/jpeg,image/webp"
                            disabled=move || busy.get() || issue.get() on:change=on_upload
                            class="block w-full text-sm" />
                        <span class="block text-xs text-muted-foreground">{upload_hint.get_value()}</span>
                    </label>
                </Show>
                {move || upload_notice.get().map(|(success, label)| view! {
                    <p role=if success { "status" } else { "alert" }
                        class="text-sm text-muted-foreground">{label}</p>
                })}
                {move || state.get().map(|editor| {
                    let current = editor.cover.media_id.clone();
                    let choices = if editor.can_choose { editor.choices } else { Vec::new() };
                    let current_missing = current.as_ref().is_some_and(|id| {
                        !choices.iter().any(|choice| &choice.id == id)
                    });
                    view! {
                        <label class="block space-y-1 text-sm">
                            <span>{image_label.get_value()}</span>
                            <select prop:value=move || selected.get()
                                disabled=move || busy.get() || issue.get()
                                on:change=move |event| {
                                    pending_upload.set(None);
                                    upload_notice.set(None);
                                    selected.set(event_target_value(&event));
                                }
                                class="block w-full rounded-lg border border-border bg-background p-2">
                                <option value="">{none_label.get_value()}</option>
                                {current_missing.then(|| view! {
                                    <option value=current.unwrap_or_default()>{current_label.get_value()}</option>
                                })}
                                {choices.into_iter().map(|choice| view! {
                                    <option value=choice.id>{choice.original_name}</option>
                                }).collect_view()}
                            </select>
                        </label>
                    }
                })}
                <Show when=move || state.get().is_some()>
                    <button type="button" on:click=save
                        disabled=move || busy.get() || issue.get() || state.get().is_none_or(|editor| selected.get() == editor.cover.media_id.unwrap_or_default())
                        class="rounded-lg bg-primary px-3 py-2 text-sm text-primary-foreground disabled:opacity-50">
                        {save_label.get_value()}
                    </button>
                </Show>
                <Show when=move || issue.get() || upload_notice.get().is_some_and(|(success, _)| !success)>
                    <button type="button" disabled=move || busy.get()
                        class="text-sm underline disabled:opacity-50" on:click=move |_| load.run(())>
                        {reload_label.get_value()}
                    </button>
                </Show>
            </Show>
        </div>
    }
}
