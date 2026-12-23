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
    let load = Callback::new(move |()| {
        if !scope.can_write() || busy.get_untracked() {
            return;
        }
        busy.set(true);
        issue.set(false);
        state.set(None);
        let (topic_id, locale) = target.get_value();
        spawn_local(async move {
            let result = load_cover_editor(scope, topic_id, locale).await;
            if !scope.current() {
                return;
            }
            if let Ok(editor) = result {
                on_cover_change.run(editor.cover.cover_url.clone());
                let _ = selected.try_set(editor.cover.media_id.clone().unwrap_or_default());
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

    view! {
        <div class="space-y-2 rounded-xl border border-border p-3">
            <button type="button" aria-expanded=move || open.get()
                class="text-sm font-semibold hover:underline"
                on:click=move |_| {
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
                                on:change=move |event| selected.set(event_target_value(&event))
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
                <Show when=move || issue.get()>
                    <button type="button" class="text-sm underline" on:click=move |_| load.run(())>
                        {reload_label.get_value()}
                    </button>
                </Show>
            </Show>
        </div>
    }
}
