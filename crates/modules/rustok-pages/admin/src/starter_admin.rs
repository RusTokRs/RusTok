use crate::access::effective_permissions_grant;
use crate::i18n::t;
use crate::model::{
    PageStarterCopy, PageStarterMetadataUpdate, PageStarterReplacement, PageStarterSummary,
};
use crate::transport;
use leptos::ev::SubmitEvent;
use leptos::prelude::*;
use leptos::task::spawn_local;
use rustok_auth_ui::ui::leptos::hooks::{use_current_user, use_tenant, use_token};
use rustok_ui_leptos::{Button, ButtonVariant, Input, Select, SelectOption, Size};

// The selection keeps the observed revision and request context, not merely the key.
type Selection = (String, String, Option<String>, Option<String>);

#[derive(Clone)]
struct CopySelection {
    key: String,
    revision: Option<String>,
    token: Option<String>,
    tenant: Option<String>,
}

#[component]
pub(crate) fn StarterCatalogManager(
    starter_generation: RwSignal<u64>,
    default_locale: String,
) -> impl IntoView {
    let token = use_token();
    let tenant = use_tenant();
    let user = use_current_user();
    let allowed = Signal::derive(move || {
        user.get()
            .is_some_and(|user| effective_permissions_grant(&user.permissions, "pages:manage"))
    });
    let text = |key, fallback| t(Some(&default_locale), key, fallback);
    let title = text("pages.starter.manageTitle", "Manage starter catalog");
    let hint = text(
        "pages.starter.manageHint",
        "Only tenant starters can be changed. Editing metadata does not change the document or apply the suggested layout.",
    );
    let copy_label = StoredValue::new(text("pages.starter.copy", "Copy starter"));
    let copy_key_label = StoredValue::new(text("pages.starter.key", "Starter key"));
    let copy_help = StoredValue::new(text(
        "pages.starter.copyHelp",
        "Choose a new key and name. The original starter and its pages are not changed.",
    ));
    let copied = StoredValue::new(text("pages.starter.copied", "Starter copied"));
    let copy_cancel_label = StoredValue::new(text("pages.starter.cancel", "Cancel"));
    let copy_name_label = StoredValue::new(text("pages.starter.name", "Starter name"));
    let built_in = text("pages.starter.builtin", "Built-in (read only)");
    let tenant_label = text("pages.starter.tenant", "Tenant starter");
    let edit_label = text("pages.starter.edit", "Edit");
    let name_label = text("pages.starter.name", "Starter name");
    let category_label = text("pages.starter.category", "Category");
    let description_label = text("pages.starter.description", "Description");
    let cover_label = StoredValue::new(text("pages.starter.cover", "Cover image URL"));
    let cover_help = StoredValue::new(text(
        "pages.starter.coverHelp",
        "Paste a public HTTPS image URL. The image is opened only when requested.",
    ));
    let cover_open = StoredValue::new(text("pages.starter.coverOpen", "Open cover"));
    let cover_clear = StoredValue::new(text("pages.starter.coverClear", "Remove cover"));
    let layout_label = text("pages.starter.layoutKey", "Suggested layout key");
    let save_label = text("pages.starter.saveChanges", "Save changes");
    let delete_label = text("pages.starter.delete", "Delete starter");
    let delete_warning = text(
        "pages.starter.deleteWarning",
        "Delete this tenant starter? If it overrides a built-in, the built-in will become visible again.",
    );
    let confirm_label = text("pages.starter.confirmDelete", "Confirm deletion");
    let cancel_label = text("pages.starter.cancel", "Cancel");
    let reload_label = text("pages.starter.reload", "Reload catalog and discard edits");
    let context_error = text(
        "pages.starter.contextError",
        "Session or tenant changed. Reload and try again.",
    );
    let saved_message = text("pages.starter.updated", "Starter updated");
    let deleted_message = text("pages.starter.deleted", "Starter deleted");
    let not_deleted = text("pages.starter.notDeleted", "Starter was not deleted");
    let operation_error = text(
        "pages.starter.operationError",
        "Changes were not applied. Edits are retained; reload the catalog to resolve a revision conflict.",
    );
    let loading = text("pages.starter.loading", "Loading starters...");
    let unavailable = text("pages.starter.unavailable", "Starter catalog unavailable");

    let visual_edit = StoredValue::new(text("pages.starter.visualEdit", "Edit in Fly"));
    let workspace_path = StoredValue::new(
        use_context::<rustok_ui_core::UiRouteContext>()
            .unwrap_or_default()
            .module_route_base("pages"),
    );
    let recovery_label = StoredValue::new(text(
        "pages.starter.recoveryTitle",
        "Recover starter from JSON",
    ));
    let selection = RwSignal::new(None::<Selection>);
    let copy_selection = RwSignal::new(None::<CopySelection>);
    let copy_key = RwSignal::new(String::new());
    let copy_name = RwSignal::new(String::new());
    let interactive = RwSignal::new(false);
    Effect::new(move |_| interactive.set(true));
    let name = RwSignal::new(String::new());
    let category = RwSignal::new(String::new());
    let description = RwSignal::new(String::new());
    let layout = RwSignal::new(String::new());
    let cover = RwSignal::new(String::new());
    let cover_edited = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let confirming = RwSignal::new(false);
    let feedback = RwSignal::new(None::<(bool, String)>);

    let catalog = Resource::new(
        move || {
            (
                token.get(),
                tenant.get(),
                starter_generation.get(),
                allowed.get(),
                user.get().map(|viewer| viewer.id),
            )
        },
        move |(token, tenant, generation, allowed, actor)| async move {
            let result: Result<Vec<PageStarterSummary>, String> = if allowed {
                transport::fetch_page_starters(token, tenant.clone())
                    .await
                    .map_err(|err| err.to_string())
            } else {
                Ok(Vec::new())
            };
            (tenant, generation, actor, result)
        },
    );

    let copy = Callback::new({
        let context_error = context_error.clone();
        let operation_error = operation_error.clone();
        move |event: SubmitEvent| {
            event.prevent_default();
            if busy.get_untracked() || !allowed.get_untracked() {
                return;
            }
            let Some(chosen) = copy_selection.get_untracked() else {
                return;
            };
            if token.get_untracked() != chosen.token || tenant.get_untracked() != chosen.tenant {
                feedback.set(Some((false, context_error.clone())));
                return;
            }
            let context_error = context_error.clone();
            let operation_error = operation_error.clone();
            let copied = copied.get_value();
            busy.set(true);
            feedback.set(None);
            let input = PageStarterCopy {
                source_key: chosen.key,
                expected_source_revision: chosen.revision,
                key: copy_key.get_untracked(),
                name: copy_name.get_untracked(),
            };
            spawn_local(async move {
                let result = transport::copy_page_starter(
                    chosen.token.clone(),
                    chosen.tenant.clone(),
                    input,
                )
                .await;
                if token.get_untracked() != chosen.token || tenant.get_untracked() != chosen.tenant
                {
                    feedback.set(Some((false, context_error)));
                } else {
                    match result {
                        Ok(created) => {
                            copy_selection.set(None);
                            feedback.set(Some((true, format!("{copied}: {}", created.key))));
                            starter_generation
                                .update(|generation| *generation = generation.wrapping_add(1));
                        }
                        Err(error) => {
                            feedback.set(Some((false, format!("{operation_error}: {error}"))))
                        }
                    }
                }
                busy.set(false);
            });
        }
    });
    let save = Callback::new({
        let context_error = context_error.clone();
        let operation_error = operation_error.clone();
        move |event: SubmitEvent| {
            event.prevent_default();
            if busy.get_untracked() || !allowed.get_untracked() {
                return;
            }
            let Some((key, revision, chosen_token, chosen_tenant)) = selection.get_untracked()
            else {
                return;
            };
            if token.get_untracked() != chosen_token || tenant.get_untracked() != chosen_tenant {
                feedback.set(Some((false, context_error.clone())));
                return;
            }
            let description_value = description.get_untracked();
            let input = PageStarterMetadataUpdate {
                key,
                expected_revision: revision,
                name: name.get_untracked(),
                category: category.get_untracked(),
                description: (!description_value.trim().is_empty()).then_some(description_value),
                thumbnail_url: cover_edited.get_untracked().then(|| {
                    let url = cover.get_untracked();
                    let url = url.trim();
                    (!url.is_empty()).then(|| url.to_owned())
                }),
                default_template_key: layout.get_untracked(),
            };
            let context_error = context_error.clone();
            let operation_error = operation_error.clone();
            let saved_message = saved_message.clone();
            busy.set(true);
            feedback.set(None);
            spawn_local(async move {
                let result = transport::update_starter_metadata(
                    chosen_token.clone(),
                    chosen_tenant.clone(),
                    input,
                )
                .await;
                if token.get_untracked() != chosen_token || tenant.get_untracked() != chosen_tenant
                {
                    feedback.set(Some((false, context_error)));
                } else {
                    match result {
                        Ok(_) => {
                            selection.set(None);
                            confirming.set(false);
                            feedback.set(Some((true, saved_message)));
                            starter_generation
                                .update(|generation| *generation = generation.wrapping_add(1));
                        }
                        Err(error) => {
                            feedback.set(Some((false, format!("{operation_error}: {error}"))))
                        }
                    }
                }
                busy.set(false);
            });
        }
    });

    let delete = Callback::new({
        let context_error = context_error.clone();
        let operation_error = operation_error.clone();
        move |()| {
            if busy.get_untracked() || !allowed.get_untracked() || !confirming.get_untracked() {
                return;
            }
            let Some((key, revision, chosen_token, chosen_tenant)) = selection.get_untracked()
            else {
                return;
            };
            if token.get_untracked() != chosen_token || tenant.get_untracked() != chosen_tenant {
                feedback.set(Some((false, context_error.clone())));
                return;
            }
            let context_error = context_error.clone();
            let operation_error = operation_error.clone();
            let deleted_message = deleted_message.clone();
            let not_deleted = not_deleted.clone();
            busy.set(true);
            feedback.set(None);
            spawn_local(async move {
                let result = transport::delete_starter(
                    chosen_token.clone(),
                    chosen_tenant.clone(),
                    key,
                    revision,
                )
                .await;
                if token.get_untracked() != chosen_token || tenant.get_untracked() != chosen_tenant
                {
                    feedback.set(Some((false, context_error)));
                } else {
                    match result {
                        Ok(true) => {
                            selection.set(None);
                            confirming.set(false);
                            feedback.set(Some((true, deleted_message)));
                            starter_generation
                                .update(|generation| *generation = generation.wrapping_add(1));
                        }
                        Ok(false) => feedback.set(Some((false, not_deleted))),
                        Err(error) => {
                            feedback.set(Some((false, format!("{operation_error}: {error}"))))
                        }
                    }
                }
                busy.set(false);
            });
        }
    });

    view! {
        <section hidden=move || !allowed.get() class="rounded-2xl border border-border bg-card p-4 shadow-sm">
            <h2 class="font-semibold">{title}</h2>
            <p class="mt-1 text-xs text-muted-foreground">{hint}</p>
            <button type="button" class="mt-2 text-xs underline" disabled=move || busy.get() on:click=move |_| {
                selection.set(None); copy_selection.set(None); confirming.set(false); feedback.set(None);
                starter_generation.update(|generation| *generation = generation.wrapping_add(1));
            }>{reload_label}</button>
            <a class="text-sm underline" target="_blank" rel="noopener noreferrer"
                href=crate::starter_editor::recovery_href(&workspace_path.get_value())>
                {recovery_label.get_value()}
            </a>
            <Suspense fallback=move || view! { <p>{loading.clone()}</p> }>
                {move || catalog.get().map(|(loaded_tenant, generation, actor, result)| {
                    if loaded_tenant != tenant.get() || generation != starter_generation.get()
                        || actor != user.get().map(|viewer| viewer.id) {
                        return view! { <p role="alert">{unavailable.clone()}</p> }.into_any();
                    }
                    match result {
                        Err(error) => view! { <p role="alert">{format!("{}: {}", unavailable, error)}</p> }.into_any(),
                        Ok(items) => view! {
                            <ul class="mt-3 space-y-2">
                                {items.into_iter().map(|item| {
                                    let display = format!("{} ({})", item.name, item.key);
                                    let revision = item.revision.clone();
                                    let visual_href = revision.as_deref().map(|revision| {
                                        crate::starter_editor::editor_href(&workspace_path.get_value(), &item.key, revision)
                                    });
                                    // Older servers returned unfiltered thumbnail metadata.
                                    let cover_href = item.thumbnail_url.clone().filter(|url| {
                                        url.get(..8).is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"))
                                    });
                                    let select_item = item.clone();
                                    let copy_item = item;
                                    let edit_tenant = loaded_tenant.clone();
                                    let edit_actor = actor.clone();
                                    let row_tenant = loaded_tenant.clone();
                                    let row_actor = actor.clone();
                                    let label = if revision.is_some() { tenant_label.clone() } else { built_in.clone() };
                                    let edit = edit_label.clone();
                                    view! {
                                        <li class="rounded-lg border border-border p-2 text-sm">
                                            <div>{display}</div><div class="text-xs text-muted-foreground">{label}</div>
                                            {revision.map(|revision| view! {
                                                <button type="button" class="text-xs underline" disabled=move || busy.get() on:click=move |_| {
                                                    if busy.get_untracked() || !allowed.get_untracked()
                                                        || edit_tenant != tenant.get_untracked()
                                                        || edit_actor != user.get_untracked().map(|viewer| viewer.id)
                                                        || generation != starter_generation.get_untracked()
                                                    {
                                                        return;
                                                    }
                                                    let item = select_item.clone();
                                                    name.set(item.name); category.set(item.category);
                                                    description.set(item.description.unwrap_or_default());
                                                    layout.set(item.default_template_key);
                                                    cover.set(item.thumbnail_url.unwrap_or_default());
                                                    cover_edited.set(false);
                                                    selection.set(Some((item.key, revision.clone(), token.get_untracked(), tenant.get_untracked())));
                                                    copy_selection.set(None); confirming.set(false); feedback.set(None);
                                                }>{edit}</button>
                                            })}
                                            {cover_href.map(|href| view! {
                                                <a class="ml-2 text-xs underline" href=href target="_blank" rel="noopener noreferrer">{cover_open.get_value()}</a>
                                            })}
                                            {interactive.get().then_some(visual_href).flatten().map(|href| view! {
                                                <a class="ml-2 text-xs underline" href=href target="_blank" rel="noopener noreferrer">{visual_edit.get_value()}</a>
                                            })}
                                            {interactive.get().then(|| view! {
                                                <Button r#type="button" class="ml-2" size=Size::Xs variant=ButtonVariant::Outline
                                                    disabled=move || busy.get()
                                                    on_click=Box::new(move || {
                                                        if busy.get_untracked() || !allowed.get_untracked()
                                                            || row_tenant != tenant.get_untracked()
                                                            || row_actor != user.get_untracked().map(|viewer| viewer.id)
                                                            || generation != starter_generation.get_untracked()
                                                        {
                                                            return;
                                                        }
                                                        selection.set(None);
                                                        confirming.set(false);
                                                        feedback.set(None);
                                                        copy_key.set(String::new());
                                                        copy_name.set(copy_item.name.clone());
                                                        copy_selection.set(Some(CopySelection {
                                                            key: copy_item.key.clone(),
                                                            revision: copy_item.revision.clone(),
                                                            token: token.get_untracked(),
                                                            tenant: tenant.get_untracked(),
                                                        }));
                                                    })
                                                >{copy_label.get_value()}</Button>
                                            })}
                                        </li>
                                    }
                                }).collect_view()}
                            </ul>
                        }.into_any(),
                    }
                })}
            </Suspense>
            {move || selection.get()
                .filter(|(_, _, selected_token, selected_tenant)| *selected_token == token.get() && *selected_tenant == tenant.get())
                .map(|(key, _, _, _)| {
                let name_label = name_label.clone(); let category_label = category_label.clone();
                let description_label = description_label.clone(); let layout_label = layout_label.clone();
                let save_label = save_label.clone(); let delete_label = delete_label.clone();
                let delete_warning = delete_warning.clone(); let confirm_label = confirm_label.clone();
                let cancel_label = cancel_label.clone();
                view! {
                    <form class="mt-3 space-y-2" on:submit=move |event| save.run(event)>
                        <p class="text-xs font-semibold">{key}</p>
                        <label class="block text-xs">{name_label}<input required disabled=move || busy.get() class="w-full rounded border border-input bg-background p-2" prop:value=move || name.get() on:input=move |event| name.set(event_target_value(&event)) /></label>
                        <label class="block text-xs">{category_label}<input required disabled=move || busy.get() class="w-full rounded border border-input bg-background p-2" prop:value=move || category.get() on:input=move |event| category.set(event_target_value(&event)) /></label>
                        <label class="block text-xs">{description_label}<textarea disabled=move || busy.get() class="w-full rounded border border-input bg-background p-2" prop:value=move || description.get() on:input=move |event| description.set(event_target_value(&event)) /></label>
                        <label class="block text-xs">{layout_label}<input required disabled=move || busy.get() class="w-full rounded border border-input bg-background p-2" prop:value=move || layout.get() on:input=move |event| layout.set(event_target_value(&event)) /></label>
                        <label class="block text-xs">
                            {cover_label.get_value()}
                            <Input r#type="url" value=cover.read_only() attr:maxlength=1024 disabled=Signal::derive(move || busy.get())
                                on_change=Callback::new(move |value| {
                                    cover.set(value);
                                    cover_edited.set(true);
                                }) />
                        </label>
                        <p class="text-xs text-muted-foreground">{cover_help.get_value()}</p>
                        <Button r#type="button" size=Size::Sm variant=ButtonVariant::Outline
                            disabled=move || busy.get() on_click=Box::new(move || {
                                cover.set(String::new()); cover_edited.set(true);
                            })>{cover_clear.get_value()}</Button>
                        <button type="submit" disabled=move || busy.get() class="rounded bg-primary px-3 py-2 text-xs text-primary-foreground disabled:opacity-50">{save_label}</button>
                        <button type="button" disabled=move || busy.get() class="ml-2 text-xs text-destructive underline" on:click=move |_| confirming.set(true)>{delete_label}</button>
                        {move || confirming.get().then(|| view! {
                            <div class="rounded border border-destructive/40 p-2 text-xs" role="alert">
                                <p>{delete_warning.clone()}</p>
                                <button type="button" disabled=move || busy.get() class="mt-2 text-destructive underline" on:click=move |_| delete.run(())>{confirm_label.clone()}</button>
                                <button type="button" disabled=move || busy.get() class="ml-2 underline" on:click=move |_| confirming.set(false)>{cancel_label.clone()}</button>
                            </div>
                        })}
                    </form>
                }
            })}
            {move || copy_selection.get().map(|source| view! {
                <form class="mt-3 space-y-2" on:submit=move |event| copy.run(event)>
                    <p class="text-xs font-semibold">{source.key}</p>
                    <p class="text-xs">{copy_help.get_value()}</p>
                    <label class="block text-xs">
                        {copy_key_label.get_value()}
                        <Input required=true value=copy_key.read_only() set_value=copy_key.write_only() disabled=Signal::derive(move || busy.get()) />
                    </label>
                    <label class="block text-xs">
                        {copy_name_label.get_value()}
                        <Input required=true value=copy_name.read_only() set_value=copy_name.write_only() disabled=Signal::derive(move || busy.get()) />
                    </label>
                    <Button r#type="submit" size=Size::Sm disabled=move || busy.get()>{copy_label.get_value()}</Button>
                    <Button r#type="button" variant=ButtonVariant::Outline size=Size::Sm disabled=move || busy.get()
                        on_click=Box::new(move || copy_selection.set(None))>{copy_cancel_label.get_value()}</Button>
                </form>
            })}
            {move || feedback.get().map(|(ok, message)| view! { <p class="mt-2 text-xs" role=if ok { "status" } else { "alert" }>{message}</p> })}
        </section>
    }
}

/// Replaces a selected tenant starter's body from this exact saved page translation.
#[component]
pub(crate) fn ReplaceStarterFromPage(
    page_id: String,
    locale: String,
    starter_generation: RwSignal<u64>,
) -> impl IntoView {
    let token = use_token();
    let tenant = use_tenant();
    let user = use_current_user();
    let allowed = Signal::derive(move || {
        user.get()
            .is_some_and(|user| effective_permissions_grant(&user.permissions, "pages:manage"))
    });
    let ui_locale = use_context::<rustok_ui_core::UiRouteContext>()
        .unwrap_or_default()
        .locale;
    let text = |key, fallback| t(ui_locale.as_deref(), key, fallback);
    let heading = StoredValue::new(text(
        "pages.starter.replaceTitle",
        "Replace starter content",
    ));
    let hint = StoredValue::new(text(
        "pages.starter.replaceHint",
        "Replaces the starter body from the saved copy in this locale, not unsaved edits. The starter metadata and existing pages do not change.",
    ));
    let prompt = StoredValue::new(text(
        "pages.starter.replaceSelect",
        "Select a tenant starter",
    ));
    let loading = StoredValue::new(text("pages.starter.loading", "Loading starters…"));
    let empty = StoredValue::new(text(
        "pages.starter.replaceEmpty",
        "No tenant starters to replace.",
    ));
    let unavailable = StoredValue::new(text(
        "pages.starter.unavailable",
        "Starter catalog unavailable",
    ));
    let reload = StoredValue::new(text("pages.starter.replaceReload", "Reload starters"));
    let saved = StoredValue::new(text(
        "pages.starter.replaced",
        "Starter content replaced from",
    ));
    let reload_note = StoredValue::new(text(
        "pages.starter.replaceCheck",
        "Check the catalog before retrying. The response may not confirm whether the replacement was saved.",
    ));
    let source = StoredValue::new(format!(
        "{}: {locale}",
        text("pages.starter.sourceLocale", "Source locale")
    ));
    let chosen_revision = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let feedback = RwSignal::new(None::<(bool, String)>);
    let interactive = RwSignal::new(false);
    Effect::new(move |_| interactive.set(true));
    let open = RwSignal::new(false);
    let identity = move || {
        (
            token.get(),
            tenant.get(),
            user.get().map(|viewer| viewer.id),
        )
    };
    let scope = move || (identity(), starter_generation.get());
    // Local resource: no token or stale tenant catalog is serialized into the SSR HTML.
    let catalog = LocalResource::new(move || {
        let captured = scope();
        let enabled = open.get() && allowed.get();
        async move {
            if !enabled {
                return None;
            }
            let (token, tenant, _) = &captured.0;
            let response = transport::fetch_page_starters(token.clone(), tenant.clone())
                .await
                .map_err(|error| error.to_string());
            Some((captured, response))
        }
    });
    let current_catalog = move || match catalog.get().flatten() {
        Some((captured, result)) if captured == scope() => Some(result),
        _ => None,
    };
    let target_for_revision = move || {
        let revision = chosen_revision.get();
        current_catalog()?
            .ok()?
            .into_iter()
            .find(|row| row.revision.as_deref() == Some(revision.as_str()))
    };
    let options = Signal::derive(move || {
        current_catalog()
            .and_then(Result::ok)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|row| {
                let revision = row.revision?;
                Some(SelectOption::new(
                    revision,
                    format!("{} ({})", row.name, row.key),
                ))
            })
            .collect::<Vec<_>>()
    });
    let submit = Callback::new(move |event: SubmitEvent| {
        event.prevent_default();
        if busy.get_untracked() || !allowed.get_untracked() {
            return;
        }
        let Some(row) = untrack(target_for_revision) else {
            return;
        };
        let Some(expected_revision) = row.revision else {
            return;
        };
        let captured = untrack(identity);
        let input = PageStarterReplacement {
            page_id: page_id.clone(),
            locale: locale.clone(),
            key: row.key,
            expected_revision,
        };
        busy.set(true);
        feedback.set(None);
        spawn_local(async move {
            let result =
                transport::replace_starter_from_page(captured.0.clone(), captured.1.clone(), input)
                    .await;
            if feedback.is_disposed() {
                return;
            }
            if untrack(identity) == captured && allowed.get_untracked() {
                match result {
                    Ok(snapshot) => feedback.set(Some((
                        true,
                        format!(
                            "{}: {} / {} / {}",
                            saved.get_value(),
                            snapshot.source_locale,
                            snapshot.source_state,
                            snapshot.source_revision
                        ),
                    ))),
                    Err(error) => feedback.set(Some((
                        false,
                        format!("{} {}", error, reload_note.get_value()),
                    ))),
                }
                starter_generation.update(|generation| *generation = generation.wrapping_add(1));
            }
            chosen_revision.set(String::new());
            busy.set(false);
        });
    });

    view! {
        <Show when=move || interactive.get() && allowed.get()>
            <section class="space-y-2 rounded-2xl border border-border bg-card p-4">
                <Button r#type="button" variant=ButtonVariant::Outline
                    disabled=Signal::derive(move || busy.get())
                    on_click=Box::new(move || {
                        open.update(|value| *value = !*value);
                        chosen_revision.set(String::new());
                        feedback.set(None);
                    })>{heading.get_value()}</Button>
                <Show when=move || open.get()>
                    <p class="text-sm">{hint.get_value()}</p>
                    <p class="text-sm">{source.get_value()}</p>
                    <form class="space-y-2" on:submit=move |event| submit.run(event)>
                        <Select options placeholder=prompt.get_value() aria_label=prompt.get_value()
                            value=chosen_revision.read_only() set_value=chosen_revision.write_only()
                            disabled=Signal::derive(move || busy.get() || options.get().is_empty()) />
                        <Button r#type="submit" variant=ButtonVariant::Destructive
                            disabled=Signal::derive(move || busy.get() || target_for_revision().is_none())>{heading.get_value()}</Button>
                    </form>
                    {move || match current_catalog() {
                        None => Some(view! { <p role="status">{loading.get_value()}</p> }.into_any()),
                        Some(Err(error)) => Some(view! {
                            <p role="alert">{unavailable.get_value()}{": "}{error}</p>
                            <Button r#type="button" variant=ButtonVariant::Outline
                                on_click=Box::new(move || starter_generation.update(|value| *value = value.wrapping_add(1)))>{reload.get_value()}</Button>
                        }.into_any()),
                        Some(Ok(_)) if options.get().is_empty() => Some(view! { <p role="status">{empty.get_value()}</p> }.into_any()),
                        _ => None,
                    }}
                    {move || feedback.get().map(|(ok, message)| view! {
                        <p role=if ok { "status" } else { "alert" }>{message}</p>
                    })}
                </Show>
            </section>
        </Show>
    }
}
