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
                    && (grant.eq_ignore_ascii_case(action)
                        || grant.eq_ignore_ascii_case("manage")
                        || grant == "*")
            })
    })
}

pub(super) fn category_image_access() -> Signal<bool> {
    let auth = use_auth();
    let modules = use_context::<UiEnabledModules>();
    Signal::derive(move || {
        auth.client_scope().is_ready()
            && modules.as_ref().is_some_and(|modules| {
                ["product", "taxonomy", "media"]
                    .iter()
                    .all(|module| modules.0.contains(*module))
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
    let current = StoredValue::new(t("product-category-image-current", "Current image"));
    let none = t("product-category-image-none", "No image");
    let selected = StoredValue::new(t("product-category-image-selected", "Selection to save"));
    let save = StoredValue::new(t("product-category-image-save", "Save image"));
    let clear = StoredValue::new(t("product-category-image-clear", "Select no image"));
    let reload = StoredValue::new(t("product-category-image-reload", "Reload image"));
    let loading = StoredValue::new(t(
        "product-category-image-loading",
        "Loading category image…",
    ));
    let load_error = StoredValue::new(t(
        "product-category-image-load-error",
        "Could not load the category image.",
    ));
    let save_error = StoredValue::new(t(
        "product-category-image-save-error",
        "Could not confirm the change. Reload the image before editing again.",
    ));
    let saved_text = StoredValue::new(t("product-category-image-saved", "Category image saved."));
    let auth = use_auth();
    let access = category_image_access();
    let token = use_token();
    let tenant = use_tenant();
    let preview_auth = auth.clone();
    let preview_allowed = Signal::derive(move || {
        access.get()
            && preview_auth.client_scope().is_ready()
            && preview_auth
                .user()
                .get()
                .is_some_and(|user| has_permission(&user.permissions, "media", "read"))
    });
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
        if busy.get_untracked() || !access.get_untracked() {
            return;
        }
        let stamp = auth.client_scope_untracked();
        let Some(actor) = auth.user().get_untracked().map(|user| user.id) else {
            return;
        };
        let tenant_slug = tenant.get_untracked();
        let tok = token.get_untracked();
        let (category, locale) = args.get_value();
        let baseline_at_dispatch = baseline.get_untracked();
        let change = if is_write {
            let Some((_, snapshot)) = baseline_at_dispatch.as_ref() else {
                return;
            };
            let Some(next) = draft.get_untracked() else {
                return;
            };
            if next == snapshot.image_media_id
                || (next.is_some() && !picker_allowed.get_untracked())
            {
                return;
            }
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
                    && auth
                        .user()
                        .get_untracked()
                        .is_some_and(|user| user.id == actor)
                    && tenant.try_get_untracked() == Some(tenant_slug.clone())
                    && access.get_untracked()
            };
            let tenant_id = if is_write {
                baseline_at_dispatch.map(|(tenant_id, _)| tenant_id)
            } else {
                catalog_transport::fetch_bootstrap(tok.clone(), tenant_slug.clone())
                    .await
                    .ok()
                    .filter(|bootstrap| {
                        bootstrap.me.id == actor
                            && tenant_slug
                                .as_ref()
                                .is_none_or(|slug| bootstrap.current_tenant.slug == *slug)
                    })
                    .map(|bootstrap| bootstrap.current_tenant.id)
            };
            if !still_current() {
                return;
            }
            let result = if let Some(tenant_id) = tenant_id {
                catalog_transport::request_category_image(
                    tok,
                    tenant_slug.clone(),
                    tenant_id.clone(),
                    actor.clone(),
                    locale,
                    category.clone(),
                    change,
                )
                .await
                .map(|snapshot| (tenant_id, snapshot))
            } else {
                Err(())
            };
            if !still_current() {
                return;
            }
            busy.set(false);
            match result {
                Ok((tenant_id, snapshot))
                    if snapshot.category_id == category
                        && snapshot.revision.bytes().all(|byte| byte.is_ascii_digit())
                        && snapshot.revision.parse::<i64>().is_ok()
                        && expected_media_id
                            .as_ref()
                            .is_none_or(|expected| expected == &snapshot.image_media_id) =>
                {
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
    let picker_disabled =
        Signal::derive(move || busy.get() || !picker_allowed.get() || baseline.get().is_none());
    let save_disabled = Signal::derive(move || {
        busy.get()
            || baseline.get().is_none_or(|(_, snapshot)| {
                draft.get().is_none_or(|next| {
                    next == snapshot.image_media_id || (next.is_some() && !picker_allowed.get())
                })
            })
    });
    let no_image = StoredValue::new(none);
    view! {
        <Card>
            <CardContent class="space-y-3">
                <div class="flex flex-wrap items-center justify-between gap-2">
                    <h2 class="text-sm font-semibold">{heading}" · "{category_name}</h2>
                    <Button size=Size::Sm variant=ButtonVariant::Outline on_click=Box::new(move || on_close.run(()))>{close}</Button>
                </div>
                <Show when=move || busy.get() && baseline.get().is_none()>
                    <p role="status" class="text-sm">{loading.get_value()}</p>
                </Show>
                <Show when=move || failed.get().is_some()>
                    <p role="alert" class="text-sm text-destructive">
                        {move || if failed.get() == Some(true) { save_error.get_value() } else { load_error.get_value() }}
                    </p>
                    <Button size=Size::Sm variant=ButtonVariant::Outline on_click=Box::new(move || run.run(false))>{reload.get_value()}</Button>
                </Show>
                <Show when=move || baseline.get().is_some()>
                    <div class="space-y-1">
                        <p class="text-sm font-medium">{current.get_value()}</p>
                        {move || baseline.get().map(|(tenant_id, snapshot)| match snapshot.image_media_id {
                            Some(media_id) => view! {
                                <CategoryMediaPreview tenant_id media_id allowed=preview_allowed />
                            }.into_any(),
                            None => view! { <p class="text-sm text-muted-foreground">{no_image.get_value()}</p> }.into_any(),
                        })}
                    </div>
                    {move || baseline.get().and_then(|(tenant_id, snapshot)| draft.get()
                        .filter(|next| *next != snapshot.image_media_id).map(|next| (tenant_id, next)))
                        .map({
                            move |(tenant_id, next)| view! {
                                <div class="space-y-1">
                                    <p class="text-sm font-medium">{selected.get_value()}</p>
                                    {match next {
                                        Some(media_id) => view! {
                                            <CategoryMediaPreview tenant_id media_id allowed=preview_allowed />
                                        }.into_any(),
                                        None => view! { <p class="text-sm text-muted-foreground">{no_image.get_value()}</p> }.into_any(),
                                    }}
                                </div>
                            }
                        })}
                    <div class="flex flex-wrap items-center gap-2">
                        <Show when=move || picker_allowed.get()>
                            <rustok_media_admin::MediaImagePicker disabled=picker_disabled
                                on_pick=Callback::new(move |id: String| {
                                    if !picker_disabled.get_untracked()
                                        && let Ok(id) = uuid::Uuid::parse_str(&id)
                                        && !id.is_nil()
                                    {
                                        draft.set(Some(Some(id.to_string())));
                                        saved.set(false);
                                    }
                                }) />
                        </Show>
                        <Button size=Size::Sm variant=ButtonVariant::Outline disabled=Signal::derive(move || busy.get())
                            on_click=Box::new(move || { draft.set(Some(None)); saved.set(false); })>{clear.get_value()}</Button>
                        <Button size=Size::Sm disabled=save_disabled loading=Signal::derive(move || busy.get())
                            on_click=Box::new(move || run.run(true))>{save.get_value()}</Button>
                    </div>
                </Show>
                <Show when=move || saved.get()>
                    <p role="status" class="text-sm">{saved_text.get_value()}</p>
                </Show>
            </CardContent>
        </Card>
    }
}

/// One preview, owned by the current confirmed or draft selection. A response
/// never crosses a disposed preview, an auth generation, or an expected tenant.
#[component]
fn CategoryMediaPreview(
    tenant_id: String,
    media_id: String,
    allowed: Signal<bool>,
) -> impl IntoView {
    let auth = use_auth();
    let token = use_token();
    let tenant = use_tenant();
    let locale = use_context::<UiRouteContext>().and_then(|context| context.locale);
    let loading = StoredValue::new(crate::i18n::t(
        locale.as_deref(),
        "product-category-image-preview-loading",
        "Loading image preview…",
    ));
    let unavailable = StoredValue::new(crate::i18n::t(
        locale.as_deref(),
        "product-category-image-preview-unavailable",
        "Image preview unavailable",
    ));
    let image_label = StoredValue::new(crate::i18n::t(
        locale.as_deref(),
        "product-category-image-title",
        "Category image",
    ));
    let ids = StoredValue::new((tenant_id, media_id));
    let generation = RwSignal::new(0_u64);
    let auth_for_view = auth.clone();
    let loaded = RwSignal::new(None);
    let image_failed = RwSignal::new(false);

    Effect::new(move |_| {
        let stamp = auth.client_scope();
        let tenant_slug = tenant.get();
        let actor = auth.user().get().map(|user| user.id);
        let enabled = allowed.get();
        let Some(next) = generation.get_untracked().checked_add(1) else {
            return;
        };
        generation.set(next);
        loaded.set(None);
        image_failed.set(false);
        // No request for an unsigned actor or someone without Media read.
        if !enabled || !stamp.is_ready() || actor.is_none() {
            return;
        }
        let (tenant_id, media_id) = ids.get_value();
        let token = token.get_untracked();
        let auth = auth.clone();
        spawn_local(async move {
            let preview = rustok_media_admin::fetch_media_image_preview(
                media_id,
                tenant_id,
                token,
                tenant_slug.clone(),
            )
            .await
            .ok()
            .flatten();
            if generation.try_get_untracked() == Some(next)
                && auth.client_scope_untracked() == stamp
                && auth
                    .user()
                    .try_get_untracked()
                    .flatten()
                    .map(|user| user.id)
                    == actor
                && tenant.try_get_untracked() == Some(tenant_slug.clone())
                && allowed.try_get_untracked() == Some(true)
            {
                loaded.set(Some((stamp, actor, tenant_slug, preview)));
            }
        });
    });

    move || {
        let unavailable_view = || {
            view! {
                <p role="status" class="text-sm text-muted-foreground">{unavailable.get_value()}</p>
            }
            .into_any()
        };
        let current_stamp = auth_for_view.client_scope();
        if !allowed.get() || !current_stamp.is_ready() {
            return unavailable_view();
        }
        match loaded.get() {
            Some((stamp, actor, tenant_slug, preview))
                if stamp == current_stamp
                    && actor == auth_for_view.user().get().map(|user| user.id)
                    && tenant_slug == tenant.get() =>
            {
                let Some(preview) = preview else {
                    return unavailable_view();
                };
                let has_filename = !preview.filename.is_empty();
                let rendered_generation = generation.get_untracked();
                let alt = if has_filename {
                    String::new()
                } else {
                    image_label.get_value()
                };
                view! {
                    <div class="flex items-center gap-3 min-w-0">
                        {if image_failed.get() { unavailable_view() } else { view! {
                            <img src=preview.url alt=alt width="64" height="64"
                            referrerpolicy="no-referrer" class="h-16 w-16 shrink-0 rounded-md border object-contain"
                            on:error=move |_| {
                                if generation.try_get_untracked() == Some(rendered_generation) {
                                    image_failed.set(true);
                                }
                            } />
                        }.into_any() }}
                        {has_filename.then(|| view! {
                            <span class="text-sm break-all">{preview.filename}</span>
                        })}
                    </div>
                }.into_any()
            }
            _ => view! {
                <p role="status" class="text-sm text-muted-foreground">{loading.get_value()}</p>
            }
            .into_any(),
        }
    }
}
