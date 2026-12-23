use leptos::prelude::*;
use rustok_auth_ui::ui::leptos::hooks::{use_tenant, use_token};
use rustok_ui_core::UiRouteContext;

use super::root::ForumAdminScope;
use crate::{i18n::t, transport};

#[component]
pub(super) fn CategoryVisualEditor(
    category_id: String,
    category_busy: ReadSignal<Option<String>>,
) -> impl IntoView {
    let scope = ForumAdminScope::child();
    let token = use_token();
    let tenant = use_tenant();
    let locale = use_context::<UiRouteContext>().and_then(|route| route.locale);
    let label = |key, fallback| t(locale.as_deref(), key, fallback);
    let title = StoredValue::new(label("forum.visuals.title", "Category images"));
    let image_label = StoredValue::new(label("forum.visuals.image", "Icon image"));
    let cover_label = StoredValue::new(label("forum.visuals.cover", "Category cover"));
    let clear = StoredValue::new(label("forum.visuals.clear", "Remove"));
    let save = StoredValue::new(label("forum.visuals.save", "Save images"));
    let reload = StoredValue::new(label("forum.visuals.reload", "Reload"));
    let pending = StoredValue::new(label("forum.visuals.loading", "Loading images…"));
    let saved_label = StoredValue::new(label("forum.visuals.saved", "Images saved."));
    let failed_label = StoredValue::new(label(
        "forum.visuals.failed",
        "Could not confirm images. Reload before trying again.",
    ));
    let none = StoredValue::new(label("forum.visuals.none", "No image"));
    let category_id = StoredValue::new(category_id);
    let busy = RwSignal::new(false);
    let failed = RwSignal::new(false);
    let saved = RwSignal::new(false);
    let current = RwSignal::new(None::<transport::CategoryVisuals>);
    let image = RwSignal::new(None::<String>);
    let cover = RwSignal::new(None::<String>);
    let execute = Callback::new(move |write: bool| {
        if !scope.current() || busy.get_untracked() || category_busy.get_untracked().is_some() {
            return;
        }
        let request = if write {
            let Some(snapshot) = current.get_untracked() else {
                return;
            };
            if failed.get_untracked() {
                return;
            }
            Some((
                snapshot.revision,
                image.get_untracked(),
                cover.get_untracked(),
            ))
        } else {
            current.set(None);
            None
        };
        busy.set(true);
        failed.set(false);
        saved.set(false);
        let id = category_id.get_value();
        let token = token.get_untracked();
        let tenant = tenant.get_untracked();
        scope.spawn(async move {
            let result = transport::category_visuals(token, tenant, id, request).await;
            if !scope.current() || busy.try_get_untracked().is_none() {
                return;
            }
            match result {
                Ok(snapshot) => {
                    image.set(snapshot.image_media_id.clone());
                    cover.set(snapshot.cover_media_id.clone());
                    current.set(Some(snapshot));
                    saved.set(write);
                }
                Err(_) => failed.set(true),
            }
            busy.set(false);
        });
    });
    Effect::new(move |_| {
        if category_busy.get().is_none()
            && current.get_untracked().is_none()
            && !failed.get_untracked()
        {
            execute.run(false);
        }
    });
    let picker_disabled = Signal::derive(move || {
        busy.get()
            || failed.get()
            || current.get().is_none_or(|snapshot| !snapshot.can_edit)
            || category_busy.get().is_some()
    });
    let choose_disabled = Signal::derive(move || {
        picker_disabled.get() || current.get().is_none_or(|snapshot| !snapshot.can_choose)
    });
    let save_disabled = Signal::derive(move || {
        picker_disabled.get()
            || current.get().is_none_or(|snapshot| {
                snapshot.image_media_id == image.get() && snapshot.cover_media_id == cover.get()
            })
    });
    view! {
        <section class="mt-6 space-y-3 rounded-xl border border-border p-3">
            <h3 class="text-sm font-semibold">{title.get_value()}</h3>
            <Show when=move || busy.get() && current.get().is_none()>
                <p role="status" class="text-xs text-muted-foreground">{pending.get_value()}</p>
            </Show>
            <Show when=move || failed.get()>
                <p role="alert" class="text-xs text-destructive">{failed_label.get_value()}</p>
                <button type="button" class="text-xs underline" on:click=move |_| execute.run(false)>{reload.get_value()}</button>
            </Show>
            <Show when=move || current.get().is_some()>
                <div class="space-y-2">
                    <p class="text-xs font-medium">{image_label.get_value()}</p>
                    {move || match (current.get(), image.get()) {
                        (Some(snapshot), Some(id)) if snapshot.can_preview => view! {
                            <CategoryVisualPreview tenant_id=snapshot.tenant_id media_id=id />
                        }.into_any(),
                        (_, Some(_)) => view! { <p class="text-xs text-muted-foreground">"Image selected"</p> }.into_any(),
                        _ => view! { <p class="text-xs text-muted-foreground">{none.get_value()}</p> }.into_any(),
                    }}
                    <rustok_media_admin::MediaImagePicker disabled=choose_disabled
                        on_pick=Callback::new(move |id| {
                            if scope.current() && !choose_disabled.get_untracked() {
                                image.set(Some(id));
                                saved.set(false);
                            }
                        }) />
                    <button type="button" disabled=move || picker_disabled.get() || image.get().is_none()
                        on:click=move |_| { image.set(None); saved.set(false); }
                        class="rounded border border-border px-2 py-1 text-xs disabled:opacity-50">{clear.get_value()}</button>
                </div>
                <div class="space-y-2">
                    <p class="text-xs font-medium">{cover_label.get_value()}</p>
                    {move || match (current.get(), cover.get()) {
                        (Some(snapshot), Some(id)) if snapshot.can_preview => view! {
                            <CategoryVisualPreview tenant_id=snapshot.tenant_id media_id=id />
                        }.into_any(),
                        (_, Some(_)) => view! { <p class="text-xs text-muted-foreground">"Image selected"</p> }.into_any(),
                        _ => view! { <p class="text-xs text-muted-foreground">{none.get_value()}</p> }.into_any(),
                    }}
                    <rustok_media_admin::MediaImagePicker disabled=choose_disabled
                        on_pick=Callback::new(move |id| {
                            if scope.current() && !choose_disabled.get_untracked() {
                                cover.set(Some(id));
                                saved.set(false);
                            }
                        }) />
                    <button type="button" disabled=move || picker_disabled.get() || cover.get().is_none()
                        on:click=move |_| { cover.set(None); saved.set(false); }
                        class="rounded border border-border px-2 py-1 text-xs disabled:opacity-50">{clear.get_value()}</button>
                </div>
                <button type="button" disabled=move || save_disabled.get() on:click=move |_| execute.run(true)
                    class="rounded bg-primary px-3 py-1.5 text-xs text-primary-foreground disabled:opacity-50">{save.get_value()}</button>
                <Show when=move || saved.get()>
                    <p role="status" class="text-xs text-muted-foreground">{saved_label.get_value()}</p>
                </Show>
            </Show>
        </section>
    }
}

#[component]
fn CategoryVisualPreview(tenant_id: String, media_id: String) -> impl IntoView {
    let scope = ForumAdminScope::child();
    let token = use_token();
    let tenant = use_tenant();
    let ids = StoredValue::new((tenant_id, media_id));
    let result = RwSignal::new(None::<rustok_media_admin::MediaImagePreview>);
    let failed = RwSignal::new(false);
    Effect::new(move |_| {
        if !scope.current() {
            return;
        }
        let (tenant_id, media_id) = ids.get_value();
        let token = token.get_untracked();
        let tenant = tenant.get_untracked();
        scope.spawn(async move {
            let preview =
                rustok_media_admin::fetch_media_image_preview(media_id, tenant_id, token, tenant)
                    .await
                    .ok()
                    .flatten();
            if scope.current() && result.try_get_untracked().is_some() {
                result.set(preview);
            }
        });
    });
    move || {
        result.get().filter(|_| !failed.get()).map(|preview| view! {
        <div class="flex min-w-0 items-center gap-2">
            <img src=preview.url alt="" class="h-14 w-20 rounded-lg object-cover" on:error=move |_| failed.set(true) />
            <span class="break-all text-xs text-muted-foreground">{preview.filename}</span>
        </div>
    })
    }
}
