use leptos::prelude::*;
use rustok_auth_ui::ui::leptos::hooks::{use_tenant, use_token};
use rustok_ui_core::UiRouteContext;

use crate::{core::pickable_image, i18n::t, transport};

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
    let error_label = StoredValue::new(label("media.error.loadLibrary", "Failed to load media library"));
    let retry_label = StoredValue::new(label("media.picker.retry", "Retry"));
    let labels = StoredValue::new((
        label(
            "media.picker.empty",
            "No eligible images on this page. You can browse other pages.",
        ),
        label("media.pagination.prev", "Previous"),
        label("media.pagination.next", "Next"),
    ));
    let opened = RwSignal::new(false);
    let page = RwSignal::new(1_i32);
    let retry = RwSignal::new(0_u64);
    let token = use_token();
    let tenant = use_tenant();
    let library = Resource::new(
        move || (opened.get(), page.get(), retry.get(), token.get(), tenant.get()),
        |(open, selected_page, _, token, tenant)| async move {
            if !open {
                return Ok(None);
            }
            transport::fetch_media_library(selected_page, PAGE_SIZE, token, tenant)
                .await
                .map(|payload| Some((selected_page, payload)))
        },
    );

    view! {
        <div class="space-y-2">
            <button type="button" class="rounded-md border px-3 py-1 text-sm"
                aria-expanded=move || opened.get().to_string()
                disabled=move || disabled.get()
                on:click=move |_| {
                    if disabled.get_untracked() { return; }
                    if opened.get_untracked() { opened.set(false); }
                    else { page.set(1); opened.set(true); }
                }>
                {move || if opened.get() { close_label.clone() } else { open_label.clone() }}
            </button>
            <Show when=move || opened.get()>
                <Suspense fallback=move || view! { <p role="status">{loading_label.get_value()}</p> }>
                    {move || library.get().map(|result| {
                        let (empty_label, previous_label, next_label) = labels.get_value();
                        let library = match result {
                            Ok(Some((loaded_page, library))) if loaded_page == page.get() => library,
                            Ok(Some(_)) => return view! { <p role="status">{loading_label.get_value()}</p> }.into_any(),
                            Ok(None) => return ().into_any(),
                            Err(_) => return view! {
                                <div>
                                    <p role="alert">{error_label.get_value()}</p>
                                    <button type="button" class="underline text-sm"
                                        disabled=move || disabled.get()
                                        on:click=move |_| retry.update(|value| *value = value.saturating_add(1))>
                                        {retry_label.get_value()}
                                    </button>
                                </div>
                            }.into_any(),
                        };
                        let current = page.get();
                        let has_next = u64::from(current as u32) * u64::from(PAGE_SIZE as u32) < library.total
                            && current < i32::MAX;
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
                                        view! {
                                            <li class="min-w-0">
                                                <button type="button" class="w-full rounded-md border p-2 text-sm text-left"
                                                    disabled=move || disabled.get()
                                                    on:click=move |_| {
                                                        if disabled.get_untracked() || !opened.get_untracked() { return; }
                                                        on_pick.run(image.id.clone());
                                                        opened.set(false);
                                                    }>
                                                    <img src=image.public_url alt="" loading="lazy"
                                                        attr:referrerpolicy="no-referrer" class="h-14 w-full object-contain" />
                                                    <span class="block break-words">{name}</span>
                                                </button>
                                            </li>
                                        }
                                    }).collect_view()}
                                </ul>
                                <div class="flex items-center gap-3 text-sm">
                                    <button type="button" class="underline disabled:opacity-50"
                                        disabled=move || disabled.get() || current <= 1
                                        on:click=move |_| page.set((current - 1).max(1))>{previous_label}</button>
                                    <span>{current}</span>
                                    <button type="button" class="underline disabled:opacity-50"
                                        disabled=move || disabled.get() || !has_next
                                        on:click=move |_| if has_next { page.set(current + 1); }>{next_label}</button>
                                </div>
                            </div>
                        }.into_any()
                    })}
                </Suspense>
            </Show>
        </div>
    }
}
