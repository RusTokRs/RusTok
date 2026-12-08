//! Native GET report for reviewing published Pages layout usage.

use leptos::prelude::*;
use leptos_ui_routing::use_route_query_value;
use rustok_auth_ui::ui::leptos::hooks::{use_current_user, use_tenant, use_token};
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{Button, ButtonVariant, Size};

use crate::core::{self, LAYOUT_USAGE_AFTER, LAYOUT_USAGE_KEY, LAYOUT_USAGE_LOCALE};
use crate::{i18n::t, model::PublishedCompositionState, transport};

#[component]
pub(crate) fn LayoutUsageLookup(default_locale: String) -> impl IntoView {
    let token = use_token();
    let tenant = use_tenant();
    let user = use_current_user();
    let allowed = move || {
        user.get().as_ref().is_some_and(|user| {
            crate::access::effective_permissions_grant(&user.permissions, "pages:manage")
        })
    };
    let layout_key = use_route_query_value(LAYOUT_USAGE_KEY);
    let locale = use_route_query_value(LAYOUT_USAGE_LOCALE);
    let after = use_route_query_value(LAYOUT_USAGE_AFTER);
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let workspace_path = StoredValue::new(route_context.module_route_base("pages"));
    let message =
        |key, fallback| StoredValue::new(t(route_context.locale.as_deref(), key, fallback));
    let title = message("pages.layoutUsage.title", "Published pages using a layout");
    let key_label = message("pages.layoutUsage.key", "Layout key");
    let locale_label = message("pages.symbolUsage.locale", "Document locale");
    let show = message("pages.layoutUsage.view", "Find published pages");
    let loading = message("pages.layoutUsage.loading", "Checking layout usage…");
    let empty = message(
        "pages.layoutUsage.empty",
        "No published pages use this layout in this locale.",
    );
    let failed = message("pages.layoutUsage.failed", "Could not check layout usage");
    let help = message(
        "pages.layoutUsage.help",
        "Compares the released page body with today’s layout and shared sections. Unsaved drafts and unrelated catalog changes are not counted. Nothing is published automatically.",
    );
    let current = message("pages.layoutUsage.current", "Composition matches");
    let different = message("pages.layoutUsage.different", "Review and republish");
    let blocked = message(
        "pages.layoutUsage.blocked",
        "Current layout or sections cannot be published",
    );
    let unverified = message(
        "pages.layoutUsage.unverified",
        "Composition could not be verified",
    );
    let next = message("pages.layoutUsage.next", "Next results");
    let first = message("pages.layoutUsage.first", "Back to first results");

    let fallback_locale = StoredValue::new(default_locale.clone());
    let report_scope = move || {
        if !allowed() {
            return None;
        }
        let actor = user.get()?.id;
        Some((
            actor,
            tenant.get(),
            layout_key.get()?,
            locale.get().unwrap_or_else(|| fallback_locale.get_value()),
            after.get(),
        ))
    };
    let report = Resource::new(
        move || (token.get(), report_scope()),
        |(token, scope)| async move {
            let (_, tenant, key, locale, after) = scope.as_ref()?;
            let result = transport::fetch_page_template_published_usage(
                token,
                tenant.clone(),
                key.clone(),
                locale.clone(),
                after.clone(),
            )
            .await
            .map_err(|error| error.to_string());
            Some((scope?, result))
        },
    );
    let default_locale = StoredValue::new(default_locale);
    let form_locale = move || locale.get().unwrap_or_else(|| default_locale.get_value());

    view! {
        <Show when=allowed>
            <details id="layout-published-usage" class="space-y-3 rounded-xl border border-border bg-card p-4" open=move || layout_key.get().is_some()>
                <summary class="cursor-pointer font-semibold">{title.get_value()}</summary>
                <form method="get" class="flex flex-wrap items-end gap-3">
                    <label class="flex flex-col gap-1">
                        {key_label.get_value()}
                        <input name=LAYOUT_USAGE_KEY value=move || layout_key.get().unwrap_or_default() required maxlength=128 class="rounded border border-border bg-background px-2 py-1" />
                    </label>
                    <label class="flex flex-col gap-1">
                        {locale_label.get_value()}
                        <input name=LAYOUT_USAGE_LOCALE value=form_locale required maxlength=32 class="rounded border border-border bg-background px-2 py-1" />
                    </label>
                    <Button r#type="submit" variant=ButtonVariant::Outline size=Size::Sm>{show.get_value()}</Button>
                </form>
                <Suspense fallback={
                    move || view! { <p role="status">{loading.get_value()}</p> }
                }>
                    {{
                        move || report.get().flatten().filter(|(loaded, _)| Some(loaded) == report_scope().as_ref()).map(|(scope, result)| match result {
                            Err(error) => view! { <p role="alert">{format!("{}: {error}", failed.get_value())}</p> }.into_any(),
                            Ok(page) => {
                                let key = scope.2;
                                let first_href = after.get().map(|_| core::layout_usage_href(&key, &page.locale, None));
                                let next_href = page.next_after.as_deref()
                                    .map(|after| core::layout_usage_href(&key, &page.locale, Some(after)));
                                if page.items.is_empty() && first_href.is_none() {
                                    view! { <p role="status">{empty.get_value()}</p> }.into_any()
                                } else {
                                    let rows = page.items.into_iter().map(|entry| {
                                        let href = format!("{}{}", workspace_path.get_value(), core::page_document_href(&entry.id, &page.locale));
                                        let (class, label) = match entry.composition_state {
                                            PublishedCompositionState::Current => ("text-muted-foreground", current.get_value()),
                                            PublishedCompositionState::Different => ("font-semibold", different.get_value()),
                                            PublishedCompositionState::Blocked => ("text-destructive", blocked.get_value()),
                                            PublishedCompositionState::Unverified => ("text-muted-foreground", unverified.get_value()),
                                        };
                                        view! {
                                            <li>
                                                <a class="text-primary underline" href=href rel="external">{entry.title}</a>
                                                <span class=format!("ml-2 text-sm {class}")>{label}</span>
                                            </li>
                                        }
                                    }).collect_view();
                                    view! {
                                        <p>{help.get_value()}</p>
                                        <ul class="list-disc space-y-1 pl-5">{rows}</ul>
                                        <div class="flex flex-wrap gap-3">
                                            {first_href.map(|href| view! { <a class="underline" href=href rel="external">{first.get_value()}</a> })}
                                            {next_href.map(|href| view! { <a class="underline" href=href rel="external">{next.get_value()}</a> })}
                                        </div>
                                    }.into_any()
                                }
                            }
                        })
                    }}
                </Suspense>
            </details>
        </Show>
    }
}

/// Live references that can prevent deletion, not a publication report.
#[component]
pub(crate) fn LayoutDeletionLookup(default_locale: String) -> impl IntoView {
    let token = use_token();
    let tenant = use_tenant();
    let user = use_current_user();
    let key = use_route_query_value(core::LAYOUT_BLOCKERS_KEY);
    let preferred_locale = use_route_query_value(core::LAYOUT_BLOCKERS_LOCALE);
    let after = use_route_query_value(core::LAYOUT_BLOCKERS_AFTER);
    let default_locale = StoredValue::new(default_locale);
    let scope = move || {
        let user = user.get()?;
        if user.email_verification_required
            || !crate::access::effective_permissions_grant(&user.permissions, "pages:manage")
        {
            return None;
        }
        Some((
            user.id,
            tenant.get(),
            key.get()?,
            preferred_locale
                .get()
                .unwrap_or_else(|| default_locale.get_value()),
            after.get(),
        ))
    };
    let report = Resource::new(
        move || token.get().zip(scope()),
        |request| async move {
            let (token, scope) = request?;
            let (_, tenant, key, locale, after) = &scope;
            let response = transport::fetch_layout_deletion_blockers(
                token,
                tenant.clone(),
                key.clone(),
                locale.clone(),
                after.clone(),
            )
            .await
            .map_err(|_| ());
            Some((scope, response))
        },
    );
    let ui_locale = StoredValue::new(use_context::<UiRouteContext>().unwrap_or_default().locale);
    let message =
        |key, fallback| StoredValue::new(t(ui_locale.get_value().as_deref(), key, fallback));
    let title = message(
        "pages.layoutBlockers.title",
        "Pages blocking layout deletion",
    );
    let help = message(
        "pages.layoutBlockers.help",
        "This lists current assignments in all languages, including drafts and archived pages. Pages checks again if you try to delete the layout.",
    );
    let empty = message(
        "pages.layoutBlockers.empty",
        "No current page assignments found.",
    );
    let exhausted = message(
        "pages.layoutBlockers.exhausted",
        "No further assignments found.",
    );
    let failed = message(
        "pages.layoutBlockers.failed",
        "Could not load pages blocking deletion.",
    );
    let loading = message("pages.layoutUsage.loading", "Checking layout usage…");
    let next = message("pages.layoutUsage.next", "Next results");
    let first = message("pages.layoutUsage.first", "Back to first results");

    view! {
        <Show when=move || scope().is_some() && token.get().is_some()>
            <section id=core::LAYOUT_BLOCKERS_ANCHOR class="space-y-3 rounded-xl border border-border bg-card p-4">
                <h2 class="font-semibold">{title.get_value()}</h2>
                <p>{help.get_value()}</p>
                <Suspense fallback=move || view! { <p role="status">{loading.get_value()}</p> }>
                    {move || {
                        let current = scope();
                        report.get().flatten().filter(|(loaded, _)| Some(loaded) == current.as_ref())
                            .map(|((_, _, key, _, after), result)| match result {
                                Err(_) => view! { <p role="alert">{failed.get_value()}</p> }.into_any(),
                                Ok(report) => {
                                    let first_href = after.map(|_| core::layout_blockers_href(&key, &report.preferred_locale, None));
                                    let next_href = report.next_after.as_deref().map(|cursor| {
                                        core::layout_blockers_href(&key, &report.preferred_locale, Some(cursor))
                                    });
                                    let empty_message = if first_href.is_some() {
                                        exhausted.get_value()
                                    } else {
                                        empty.get_value()
                                    };
                                    let is_empty = report.items.is_empty();
                                    let rows = report.items.into_iter().map(|entry| {
                                        let href = core::page_workspace_href(&entry.id, entry.locale.as_deref());
                                        let label = entry.title.unwrap_or(entry.id);
                                        let status = match entry.status.as_str() {
                                            "draft" => t(ui_locale.get_value().as_deref(), "pages.layoutBlockers.draft", "Draft"),
                                            "published" => t(ui_locale.get_value().as_deref(), "pages.layoutBlockers.published", "Published"),
                                            "archived" => t(ui_locale.get_value().as_deref(), "pages.layoutBlockers.archived", "Archived"),
                                            _ => entry.status,
                                        };
                                        view! {
                                            <li class="space-x-2">
                                                <a class="text-primary underline" href=href rel="external">{label}</a>
                                                <span class="text-sm text-muted-foreground">{status}</span>
                                                {entry.locale.map(|locale| view! { <span class="text-sm text-muted-foreground">{locale}</span> })}
                                            </li>
                                        }
                                    }).collect_view();
                                    view! {
                                        <p><code>{key}</code></p>
                                        {is_empty.then(|| view! { <p role="status">{empty_message}</p> })}
                                        <ul class="list-disc space-y-1 pl-5">{rows}</ul>
                                        <div class="flex flex-wrap gap-3">
                                            {first_href.map(|href| view! { <a class="underline" href=href rel="external">{first.get_value()}</a> })}
                                            {next_href.map(|href| view! { <a class="underline" href=href rel="external">{next.get_value()}</a> })}
                                        </div>
                                    }.into_any()
                                }
                            })
                    }}
                </Suspense>
            </section>
        </Show>
    }
}
