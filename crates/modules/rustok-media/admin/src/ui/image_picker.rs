use leptos::prelude::*;
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{Button, ButtonVariant, Size};

use crate::{
    core::{media_has_next_page, media_page_needs_reset, pickable_image},
    i18n::t,
    transport,
};

const PAGE_SIZE: i32 = 12;

/// Browse public image candidates in the current Media library; only the asset ID
/// is handed back. The consumer still owns reference validation and saving.
#[component]
pub fn MediaImagePicker(on_pick: Callback<String>, disabled: Signal<bool>) -> impl IntoView {
    let locale = use_context::<UiRouteContext>().and_then(|route| route.locale);
    let label = |key, fallback| t(locale.as_deref(), key, fallback);
    let open_label = label("media.picker.open", "Choose from Media");
    let close_label = label("media.picker.close", "Close image library");
    let loading_label = StoredValue::new(label("media.picker.loading", "Loading images…"));
    let error_label = StoredValue::new(label(
        "media.error.loadLibrary",
        "Failed to load media library",
    ));
    let retry_label = StoredValue::new(label("media.picker.retry", "Retry"));
    let search_label = StoredValue::new(label("media.picker.filename", "Search by filename"));
    let apply_label = StoredValue::new(label("media.picker.search", "Search"));
    let labels = StoredValue::new((
        label("media.picker.empty", "No selectable images on this page."),
        label("media.pagination.prev", "Previous"),
        label("media.pagination.next", "Next"),
    ));
    let opened = RwSignal::new(false);
    let draft_search = RwSignal::new(String::new());
    let query = RwSignal::new((1_i32, String::new()));
    let retry = RwSignal::new(0_u64);
    let token = use_token();
    let tenant = use_tenant();
    let auth = use_auth();
    let scope = Signal::derive(move || {
        let stamp = auth.client_scope();
        (stamp.generation, stamp.is_ready(), tenant.get())
    });
    let apply_search = move || {
        if disabled.get_untracked() || !scope.get_untracked().1 {
            return;
        }
        let term = draft_search.get_untracked().trim().to_owned();
        if query.get_untracked() != (1, term.clone()) {
            query.set((1, term));
        } else {
            retry.update(|value| *value = value.saturating_add(1));
        }
    };
    let change_page = move |next: i32| {
        if disabled.get_untracked() || !scope.get_untracked().1 {
            return;
        }
        if query.get_untracked().0 == next {
            retry.update(|value| *value = value.saturating_add(1));
        } else {
            query.update(|query| query.0 = next);
        }
    };
    let library = Resource::new(
        move || {
            (
                opened.get(),
                query.get(),
                retry.get(),
                token.get(),
                scope.get(),
            )
        },
        |(open, selected_query, revision, token, loaded_scope)| async move {
            if !open || !loaded_scope.1 {
                return None;
            }
            let term = (!selected_query.1.is_empty()).then(|| selected_query.1.clone());
            let mut displayed_page = selected_query.0;
            let mut result = transport::fetch_media_images(
                displayed_page,
                PAGE_SIZE,
                token.clone(),
                loaded_scope.2.clone(),
                term.clone(),
            )
            .await;
            if result.as_ref().is_ok_and(|library| {
                media_page_needs_reset(displayed_page, PAGE_SIZE, library.total)
            }) {
                displayed_page = 1;
                result = transport::fetch_media_images(
                    displayed_page,
                    PAGE_SIZE,
                    token,
                    loaded_scope.2.clone(),
                    term,
                )
                .await;
            }
            // Keep the original request identity for stale-result checks;
            // the displayed page can differ after first-page recovery.
            Some((
                selected_query,
                loaded_scope,
                revision,
                displayed_page,
                result,
            ))
        },
    );

    view! {
        <div class="space-y-2">
            <button type="button" class="rounded-md border px-3 py-1 text-sm"
                aria-expanded=move || opened.get().to_string()
                disabled=move || disabled.get() || !scope.get().1
                on:click=move |_| {
                    if disabled.get_untracked() || !scope.get_untracked().1 { return; }
                    if opened.get_untracked() { opened.set(false); }
                    else {
                        draft_search.set(String::new());
                        query.set((1, String::new()));
                        opened.set(true);
                    }
                }>
                {move || if opened.get() { close_label.clone() } else { open_label.clone() }}
            </button>
            <Show when=move || opened.get()>
                <div class="flex flex-wrap gap-2">
                    <input type="search" maxlength="255"
                        aria-label=search_label.get_value()
                        placeholder=search_label.get_value()
                        class="min-w-0 flex-1 rounded-md border px-2 py-1 text-sm"
                        disabled=move || disabled.get() || !scope.get().1
                        prop:value=move || draft_search.get()
                        on:input=move |event| draft_search.set(event_target_value(&event))
                        on:keydown=move |event| {
                            if event.key() == "Enter" && !event.is_composing() {
                                event.prevent_default();
                                event.stop_propagation();
                                apply_search();
                            }
                        } />
                    <Button variant=ButtonVariant::Outline size=Size::Sm
                        disabled=move || disabled.get() || !scope.get().1
                        on_click=Box::new(apply_search)>{apply_label.get_value()}</Button>
                </div>
                <Suspense fallback=move || view! { <p role="status">{loading_label.get_value()}</p> }>
                    {move || library.get().map(|result| {
                        let (empty_label, previous_label, next_label) = labels.get_value();
                        let Some((loaded_query, loaded_scope, revision, displayed_page, result)) = result else {
                            return ().into_any();
                        };
                        if loaded_query != query.get() || loaded_scope != scope.get() || !loaded_scope.1
                            || revision != retry.get() {
                            return view! { <p role="status">{loading_label.get_value()}</p> }.into_any();
                        }
                        let library = match result {
                            Ok(library) => library,
                            Err(_) => return view! {
                                <div>
                                    <p role="alert">{error_label.get_value()}</p>
                                    <Button variant=ButtonVariant::Link size=Size::Sm
                                        disabled=move || disabled.get() || !scope.get().1
                                        on_click=Box::new(move || {
                                            if disabled.get_untracked() || !scope.get_untracked().1 { return; }
                                            retry.update(|value| *value = value.saturating_add(1));
                                        })>
                                        {retry_label.get_value()}
                                    </Button>
                                </div>
                            }.into_any(),
                        };
                        let current = displayed_page;
                        let has_next = media_has_next_page(current, PAGE_SIZE, library.total);
                        let images = library.items.into_iter().filter(pickable_image).collect::<Vec<_>>();
                        view! {
                            <div class="rounded-md border p-3 space-y-3">
                                {images.is_empty().then(|| view! { <p role="status">{empty_label}</p> })}
                                <ul class="grid grid-cols-2 gap-2 sm:grid-cols-3">
                                    {images.into_iter().map(|image| {
                                        let name = if image.original_name.trim().is_empty() {
                                            image.filename
                                        } else {
                                            image.original_name
                                        };
                                        let loaded_query = loaded_query.clone();
                                        let loaded_scope = loaded_scope.clone();
                                        view! {
                                            <li class="min-w-0">
                                                <Button variant=ButtonVariant::Outline size=Size::Sm
                                                    class="h-auto w-full flex-col items-stretch whitespace-normal p-2 text-left"
                                                    disabled=move || disabled.get() || !scope.get().1
                                                    on_click=Box::new(move || {
                                                        if disabled.get_untracked() || !opened.get_untracked()
                                                            || loaded_query != query.get_untracked()
                                                            || scope.try_get_untracked().as_ref() != Some(&loaded_scope)
                                                            || revision != retry.get_untracked() { return; }
                                                        on_pick.run(image.id.clone());
                                                        opened.set(false);
                                                    })>
                                                    <img src=image.public_url alt="" loading="lazy"
                                                        referrerpolicy="no-referrer" class="h-14 w-full object-contain" />
                                                    <span class="block break-words">{name}</span>
                                                </Button>
                                            </li>
                                        }
                                    }).collect_view()}
                                </ul>
                                <div class="flex items-center gap-3 text-sm">
                                    <Button variant=ButtonVariant::Link size=Size::Sm
                                        disabled=move || disabled.get() || !scope.get().1 || current <= 1
                                        on_click=Box::new(move || change_page((current - 1).max(1)))>{previous_label}</Button>
                                    <span>{current}</span>
                                    <Button variant=ButtonVariant::Link size=Size::Sm
                                        disabled=move || disabled.get() || !scope.get().1 || !has_next
                                        on_click=Box::new(move || if has_next { change_page(current + 1); })>{next_label}</Button>
                                </div>
                            </div>
                        }.into_any()
                    })}
                </Suspense>
            </Show>
        </div>
    }
}
