use leptos::prelude::*;
use leptos::task::spawn_local;
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_ui_core::{UiEnabledModules, UiRouteContext};
use rustok_ui_leptos::{Button, ButtonVariant, Card, CardContent, Size};

use crate::catalog_transport::{self, AdminCategoryImage};

fn has_permission(permissions: &[String], resource: &str, action: &str) -> bool {
    permissions.iter().any(|permission| {
        let permission = permission.trim();
        matches!(permission, "*" | "*:*")
            || permission.split_once(':').is_some_and(|(name, grant)| {
                name.eq_ignore_ascii_case(resource)
                    && (grant.eq_ignore_ascii_case(action) || grant.eq_ignore_ascii_case("manage") || grant == "*")
            })
    })
}

pub(super) fn category_image_access() -> Signal<bool> {
    let auth = use_auth();
    let modules = use_context::<UiEnabledModules>();
    Signal::derive(move || {
        auth.client_scope().is_ready()
            && modules.as_ref().is_some_and(|modules| {
                ["product", "taxonomy", "media"].iter().all(|module| modules.0.contains(*module))
            })
            && auth.user().get().is_some_and(|user| {
                has_permission(&user.permissions, "products", "manage")
                    && has_permission(&user.permissions, "taxonomy", "read")
                    && has_permission(&user.permissions, "taxonomy", "update")
            })
    })
}

#[component]
pub(super) fn CategoryImageEditor(
    category_id: String,
    category_name: String,
    on_close: Callback<()>,
) -> impl IntoView {
    let locale = use_context::<UiRouteContext>().and_then(|context| context.locale);
    let t = |key, fallback| crate::i18n::t(locale.as_deref(), key, fallback);
    let heading = t("product-category-image-title", "Category image");
    let close = t("product-category-image-close", "Close");
    let current = t("product-category-image-current", "Current image asset");
    let none = t("product-category-image-none", "No image");
    let selected = t("product-category-image-selected", "Selection to save");
    let save = t("product-category-image-save", "Save image");
    let clear = t("product-category-image-clear", "Select no image");
    let reload = t("product-category-image-reload", "Reload image");
    let loading = t("product-category-image-loading", "Loading category image…");
    let load_error = StoredValue::new(t("product-category-image-load-error", "Could not load the category image."));
    let save_error = StoredValue::new(t("product-category-image-save-error", "Could not confirm the change. Reload the image before editing again."));
    let saved_text = t("product-category-image-saved", "Category image saved.");
    let auth = use_auth();
    let access = category_image_access();
    let token = use_token();
    let tenant = use_tenant();
    let picker_auth = auth.clone();
    let picker_allowed = Signal::derive(move || {
        picker_auth.user().get().is_some_and(|user| {
            has_permission(&user.permissions, "media", "read")
                && has_permission(&user.permissions, "media", "list")
        })
    });
    let args = StoredValue::new((category_id, locale.unwrap_or_else(|| "en".to_owned())));
    let baseline = RwSignal::new(None::<(String, AdminCategoryImage)>);
    let draft = RwSignal::new(None::<Option<String>>);
    let busy = RwSignal::new(false);
    let failed = RwSignal::new(None::<bool>);
    let saved = RwSignal::new(false);

    // One request per editor instance at a time. Removing the selected category
    // disposes the signals; replies then cannot update a new editor instance.
    let run = Callback::new(move |is_write: bool| {
        if busy.get_untracked() || !access.get_untracked() { return; }
        let stamp = auth.client_scope_untracked();
        let Some(actor) = auth.user().get_untracked().map(|user| user.id) else { return; };
        let tenant_slug = tenant.get_untracked();
        let tok = token.get_untracked();
        let (category, locale) = args.get_value();
        let baseline_at_dispatch = baseline.get_untracked();
        let change = if is_write {
            let Some((_, snapshot)) = baseline_at_dispatch.as_ref() else { return; };
            let Some(next) = draft.get_untracked() else { return; };
            if next == snapshot.image_media_id || (next.is_some() && !picker_allowed.get_untracked()) { return; }
            Some((snapshot.revision.clone(), next))
        } else {
            baseline.set(None);
            draft.set(None);
            None
        };
        let expected_media_id = change.as_ref().map(|(_, image)| image.clone());
        busy.set(true);
        failed.set(None);
        saved.set(false);
        let auth = auth.clone();
        spawn_local(async move {
            let still_current = || {
                busy.try_get_untracked() == Some(true)
                    && auth.client_scope_untracked() == stamp
                    && auth.user().get_untracked().is_some_and(|user| user.id == actor)
                    && tenant.try_get_untracked() == Some(tenant_slug.clone())
                    && access.get_untracked()
            };
            let tenant_id = if is_write {
                baseline_at_dispatch.map(|(tenant_id, _)| tenant_id)
            } else {
                catalog_transport::fetch_bootstrap(tok.clone(), tenant_slug.clone()).await.ok()
                    .filter(|bootstrap| bootstrap.me.id == actor
                        && tenant_slug.as_ref().is_none_or(|slug| bootstrap.current_tenant.slug == *slug))
                    .map(|bootstrap| bootstrap.current_tenant.id)
            };
            if !still_current() { return; }
            let result = if let Some(tenant_id) = tenant_id {
                request(tok, tenant_slug.clone(), tenant_id.clone(), actor.clone(), locale, category.clone(), change)
                    .await.map(|snapshot| (tenant_id, snapshot))
            } else {
                Err(())
            };
            if !still_current() { return; }
            busy.set(false);
            match result {
                Ok((tenant_id, snapshot)) if snapshot.category_id == category
                    && snapshot.revision.bytes().all(|byte| byte.is_ascii_digit())
                    && snapshot.revision.parse::<i64>().is_ok()
                    && expected_media_id.as_ref().is_none_or(|expected| expected == &snapshot.image_media_id) => {
                    baseline.set(Some((tenant_id, snapshot)));
                    draft.set(None);
                    saved.set(is_write);
                }
                _ => {
                    // CAS or an uncertain transport response: discard the old
                    // revision and require an explicit reload; never retry the write.
                    baseline.set(None);
                    draft.set(None);
                    failed.set(Some(is_write));
                }
            }
        });
    });
    Effect::new(move |_| run.run(false));
    let picker_disabled = Signal::derive(move || busy.get() || !picker_allowed.get() || baseline.get().is_none());
    let save_disabled = Signal::derive(move || busy.get() || baseline.get().is_none_or(|(_, snapshot)| {
        draft.get().is_none_or(|next| next == snapshot.image_media_id || (next.is_some() && !picker_allowed.get()))
    }));
    let no_image = StoredValue::new(none);
    view! {
        <Card>
            <CardContent class="space-y-3">
                <div class="flex flex-wrap items-center justify-between gap-2">
                    <h2 class="text-sm font-semibold">{heading}" · "{category_name}</h2>
                    <Button size=Size::Sm variant=ButtonVariant::Outline on_click=Box::new(move || on_close.run(()))>{close}</Button>
                </div>
                <Show when=move || busy.get() && baseline.get().is_none()>
                    <p role="status" class="text-sm">{loading.clone()}</p>
                </Show>
                <Show when=move || failed.get().is_some()>
                    <p role="alert" class="text-sm text-destructive">
                        {move || if failed.get() == Some(true) { save_error.get_value() } else { load_error.get_value() }}
                    </p>
                    <Button size=Size::Sm variant=ButtonVariant::Outline on_click=Box::new(move || run.run(false))>{reload.clone()}</Button>
                </Show>
                <Show when=move || baseline.get().is_some()>
                    <p class="text-sm break-all">
                        {current.clone()}": "
                        {move || baseline.get().and_then(|(_, snapshot)| snapshot.image_media_id).unwrap_or_else(|| no_image.get_value())}
                    </p>
                    <Show when=move || draft.get().is_some()>
                        <p class="text-sm break-all">{selected.clone()}": "
                            {move || draft.get().flatten().unwrap_or_else(|| no_image.get_value())}
                        </p>
                    </Show>
                    <div class="flex flex-wrap items-center gap-2">
                        <Show when=move || picker_allowed.get()>
                            <rustok_media_admin::MediaImagePicker disabled=picker_disabled
                                on_pick=Callback::new(move |id: String| {
                                    if !picker_disabled.get_untracked() {
                                        if let Ok(id) = uuid::Uuid::parse_str(&id) {
                                            if !id.is_nil() { draft.set(Some(Some(id.to_string()))); saved.set(false); }
                                        }
                                    }
                                }) />
                        </Show>
                        <Button size=Size::Sm variant=ButtonVariant::Outline disabled=Signal::derive(move || busy.get())
                            on_click=Box::new(move || { draft.set(Some(None)); saved.set(false); })>{clear.clone()}</Button>
                        <Button size=Size::Sm disabled=save_disabled loading=Signal::derive(move || busy.get())
                            on_click=Box::new(move || run.run(true))>{save.clone()}</Button>
                    </div>
                </Show>
                <Show when=move || saved.get()>
                    <p role="status" class="text-sm">{saved_text.clone()}</p>
                </Show>
            </CardContent>
        </Card>
    }
}
