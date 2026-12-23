use super::root::ForumAdminScope;
use leptos::ev::DragEvent;
use leptos::prelude::*;
use rustok_api::normalize_locale_tag;
use rustok_auth_ui::ui::leptos::hooks::{use_tenant, use_token};
use rustok_ui_leptos::{Button, ButtonVariant, Size};

use crate::core::{
    ForumAdminActionButtonKind, ForumAdminBusyAction, ForumAdminBusySurface,
    ForumAdminCategoryRenderLabels, category_card_view_model, forum_admin_action_button_class,
    forum_admin_busy_key,
};
use crate::i18n::t;
use crate::model::{
    CategoryDropPlacement, CategoryListItem, CategoryMoveRequest, category_drop_move_request,
};
use crate::transport;

fn category_card_content_lang(locale: &str) -> String {
    normalize_locale_tag(locale).unwrap_or_else(|| "und".to_string())
}

#[component]
pub(super) fn CategoryDndGrid(
    items: Vec<CategoryListItem>,
    editing_id: Option<String>,
    auth_scope: ForumAdminScope,
    busy_key: ReadSignal<Option<String>>,
    set_busy_key: WriteSignal<Option<String>>,
    set_error: WriteSignal<Option<String>>,
    on_edit: Callback<String>,
    on_delete: Callback<String>,
    set_refresh_nonce: WriteSignal<u64>,
    locale: Option<String>,
) -> impl IntoView {
    let token = use_token();
    let tenant = use_tenant();
    let (dragged_id, set_dragged_id) = signal(Option::<String>::None);

    let category_labels = ForumAdminCategoryRenderLabels {
        no_description: t(
            locale.as_deref(),
            "forum.render.noDescription",
            "No description yet.",
        ),
        editing: t(locale.as_deref(), "forum.render.editing", "Editing"),
        edit: t(locale.as_deref(), "forum.render.edit", "Edit"),
    };
    let delete_label = t(locale.as_deref(), "forum.render.delete", "Delete");
    let drag_label = t(
        locale.as_deref(),
        "forum.categories.dragHandle",
        "Drag category",
    );
    let before_label = t(
        locale.as_deref(),
        "forum.categories.dropBefore",
        "Drop before",
    );
    let inside_label = t(
        locale.as_deref(),
        "forum.categories.dropInside",
        "Drop inside",
    );
    let root_label = t(
        locale.as_deref(),
        "forum.categories.dropRoot",
        "Drop here to move to the end of root categories",
    );
    let archived_label = t(locale.as_deref(), "forum.categories.archived", "Archived");
    let move_error_prefix = t(
        locale.as_deref(),
        "forum.error.moveCategory",
        "Failed to move category",
    );

    let items_for_drop = items.clone();
    let execute_drop = Callback::new(
        move |(target_id, placement): (Option<String>, CategoryDropPlacement)| {
            if !auth_scope.current() || busy_key.get_untracked().is_some() {
                return;
            }
            let Some(category_id) = dragged_id.get_untracked() else {
                return;
            };
            set_dragged_id.set(None);
            set_error.set(None);

            let request = match category_drop_move_request(
                &items_for_drop,
                category_id.as_str(),
                target_id.as_deref(),
                placement,
            ) {
                Ok(Some(request)) => request,
                Ok(None) => return,
                Err(error) => {
                    set_error.set(Some(error));
                    return;
                }
            };
            let token_value = token.get_untracked();
            let tenant_value = tenant.get_untracked();
            let move_error_prefix = move_error_prefix.clone();
            set_busy_key.set(Some(forum_admin_busy_key(
                ForumAdminBusySurface::Category,
                ForumAdminBusyAction::Save,
                Some(request.category_id.as_str()),
            )));
            auth_scope.spawn(async move {
                let CategoryMoveRequest {
                    category_id,
                    parent_id,
                    position,
                } = request;
                match transport::move_category(
                    token_value,
                    tenant_value,
                    category_id,
                    parent_id,
                    position,
                )
                .await
                {
                    Ok(()) => set_refresh_nonce.update(|value| *value += 1),
                    Err(error) => set_error.set(Some(format!("{}: {}", move_error_prefix, error))),
                }
                set_busy_key.set(None);
            });
        },
    );

    let root_drop = execute_drop;
    view! {
        <div class="mt-6 space-y-3">
            <div
                class="rounded-2xl border border-dashed border-border bg-muted/30 px-4 py-3 text-center text-xs font-medium text-muted-foreground transition hover:border-primary/40 hover:text-foreground"
                on:dragover=move |event: DragEvent| event.prevent_default()
                on:drop=move |event: DragEvent| {
                    event.prevent_default();
                    root_drop.run((None, CategoryDropPlacement::RootEnd));
                }
            >
                {root_label}
            </div>
            {items.into_iter().map(|item| {
                let delete_label = delete_label.clone();
                let vm = category_card_view_model(
                    &item,
                    editing_id.as_deref(),
                    None,
                    locale.as_deref(),
                    &category_labels,
                );
                let content_lang = category_card_content_lang(vm.effective_locale.as_str());
                let description_lang = if item
                    .description
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|value| !value.is_empty())
                {
                    content_lang.clone()
                } else {
                    category_card_content_lang(locale.as_deref().unwrap_or_default())
                };
                let item_id = item.id.clone();
                let delete_label = delete_label.clone();
                let before_target = item.id.clone();
                let inside_target = item.id.clone();
                let drag_item_id = item.id.clone();
                let depth_class = match item.depth {
                    0 => "ml-0",
                    1 => "ml-5",
                    2 => "ml-10",
                    3 => "ml-14",
                    4 => "ml-20",
                    _ => "ml-24",
                };
                let before_drop = execute_drop;
                let inside_drop = execute_drop;
                view! {
                    <div class=format!("{depth_class} space-y-2")>
                        <div
                            class="h-2 rounded-full border border-dashed border-transparent transition hover:border-primary/50 hover:bg-primary/10"
                            title=before_label.clone()
                            on:dragover=move |event: DragEvent| event.prevent_default()
                            on:drop=move |event: DragEvent| {
                                event.prevent_default();
                                before_drop.run((Some(before_target.clone()), CategoryDropPlacement::Before));
                            }
                        ></div>
                        <article
                            class="relative overflow-hidden rounded-[1.5rem] border border-border bg-background p-5 shadow-sm transition hover:border-primary/30 hover:shadow-md"
                            draggable="true"
                            on:dragstart=move |event: DragEvent| {
                                if !auth_scope.current() || busy_key.get_untracked().is_some() {
                                    event.prevent_default();
                                    return;
                                }
                                set_error.set(None);
                                set_dragged_id.set(Some(drag_item_id.clone()));
                            }
                            on:dragend=move |_event: DragEvent| set_dragged_id.set(None)
                        >
                            <span class=format!("absolute inset-y-0 left-0 w-1.5 {}", rustok_ui_core::css_background_accent_class(vm.accent_style.as_str()))></span>
                            <div class="pl-3">
                                <div class="flex items-start justify-between gap-4">
                                    <div>
                                        <div class="flex flex-wrap items-center gap-2 text-[11px] font-semibold uppercase tracking-[0.22em] text-muted-foreground">
                                            <span dir="ltr">{vm.effective_locale.clone()}</span>
                                            <span>{format!("depth {} · position {}", item.depth, item.position)}</span>
                                            {item.is_archived.then(|| view! {
                                                <span class="rounded-full bg-destructive/10 px-2 py-0.5 text-destructive">{archived_label.clone()}</span>
                                            })}
                                            {(!item.allows_topics).then(|| view! {
                                                <span class="rounded-full bg-amber-500/10 px-2 py-0.5 text-amber-700 dark:text-amber-300">"Container only"</span>
                                            })}
                                            {item.moderated.then(|| view! {
                                                <span class="rounded-full bg-purple-500/10 px-2 py-0.5 text-purple-700 dark:text-purple-300">"Moderated"</span>
                                            })}
                                        </div>
                                        <h3
                                            data-forum-target-localized=""
                                            lang=content_lang.clone()
                                            dir="auto"
                                            class="mt-2 text-lg font-semibold text-foreground"
                                        >
                                            {vm.name.clone()}
                                        </h3>
                                    </div>
                                    <span
                                        data-forum-route-identifier=""
                                        dir="ltr"
                                        class="rounded-full border border-border px-3 py-1 text-xs font-medium text-muted-foreground"
                                    >
                                        {vm.slug_badge.clone()}
                                    </span>
                                </div>
                                <p
                                    data-forum-target-localized=""
                                    lang=description_lang
                                    dir="auto"
                                    class="mt-3 text-sm leading-6 text-muted-foreground"
                                >
                                    {vm.description.clone()}
                                </p>
                                <div class="mt-4 flex flex-wrap gap-2">
                                    <span class="rounded-full bg-muted px-2.5 py-1 text-xs font-medium text-muted-foreground">{vm.topics_count_label.clone()}</span>
                                    <span class="rounded-full bg-muted px-2.5 py-1 text-xs font-medium text-muted-foreground">{vm.replies_count_label.clone()}</span>
                                    {vm.icon_label.clone().map(|label| view! {
                                        <span class="rounded-full bg-muted px-2.5 py-1 text-xs font-medium text-muted-foreground">{label}</span>
                                    })}
                                </div>
                                <div class="mt-5 flex flex-wrap items-center gap-2">
                                    <span class="cursor-grab rounded-full border border-dashed border-border px-3 py-2 text-xs font-medium text-muted-foreground active:cursor-grabbing">
                                        {drag_label.clone()}
                                    </span>
                                    <Button
                                        variant=ButtonVariant::Outline
                                        size=Size::Sm
                                        class=forum_admin_action_button_class(ForumAdminActionButtonKind::Action)
                                        on_click=Box::new({
                                            let edit_id = item_id.clone();
                                            move || on_edit.run(edit_id.clone())
                                        })
                                        disabled=Signal::derive(move || busy_key.get().is_some())
                                    >
                                        {vm.action_label.clone()}
                                    </Button>
                                    <Button
                                        variant=ButtonVariant::Outline
                                        size=Size::Sm
                                        class=forum_admin_action_button_class(ForumAdminActionButtonKind::Delete)
                                        on_click=Box::new({
                                            let delete_id = item_id.clone();
                                            move || on_delete.run(delete_id.clone())
                                        })
                                        disabled=Signal::derive(move || busy_key.get().is_some())
                                    >
                                        {delete_label.clone()}
                                    </Button>
                                    {
                                        let archive_id = item.id.clone();
                                        let is_item_archived = item.is_archived;
                                        let archive_button_label = if is_item_archived { "Restore subtree" } else { "Archive subtree" };
                                        view! {
                                            <Button
                                                variant=ButtonVariant::Outline
                                                size=Size::Sm
                                                class="rounded-full border border-border px-3 py-1.5 text-xs font-medium text-muted-foreground transition hover:border-destructive/50 hover:text-destructive"
                                                disabled=Signal::derive(move || busy_key.get().is_some())
                                                on_click=Box::new(move || {
                                                    if !auth_scope.current() || busy_key.get_untracked().is_some() { return; }
                                                    let archive_id = archive_id.clone();
                                                    let token_value = token.get_untracked();
                                                    let tenant_value = tenant.get_untracked();
                                                    set_busy_key.set(Some(forum_admin_busy_key(
                                                        ForumAdminBusySurface::Category, ForumAdminBusyAction::Moderate,
                                                        Some(archive_id.as_str()),
                                                    )));
                                                    set_error.set(None);
                                                    auth_scope.spawn(async move {
                                                        let res = if is_item_archived {
                                                            transport::restore_category_subtree(token_value, tenant_value, archive_id).await
                                                        } else {
                                                            transport::archive_category_subtree(token_value, tenant_value, archive_id).await
                                                        };
                                                        match res {
                                                            Ok(_) => set_refresh_nonce.update(|v| *v += 1),
                                                            Err(error) => set_error.set(Some(error)),
                                                        }
                                                        set_busy_key.set(None);
                                                    });
                                                })
                                            >
                                                {archive_button_label}
                                            </Button>
                                        }
                                    }
                                </div>
                                <div
                                    class="mt-4 rounded-xl border border-dashed border-border bg-muted/30 px-3 py-2 text-center text-xs font-medium text-muted-foreground transition hover:border-primary/50 hover:bg-primary/10 hover:text-foreground"
                                    title=inside_label.clone()
                                    on:dragover=move |event: DragEvent| event.prevent_default()
                                    on:drop=move |event: DragEvent| {
                                        event.prevent_default();
                                        inside_drop.run((Some(inside_target.clone()), CategoryDropPlacement::Inside));
                                    }
                                >
                                    {inside_label.clone()}
                                </div>
                            </div>
                        </article>
                    </div>
                }
            }).collect_view()}
        </div>
    }
}
