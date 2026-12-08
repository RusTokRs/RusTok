//! Native GET report for reviewing published Pages layout usage.

use leptos::prelude::*;
use leptos_ui_routing::use_route_query_value;
use rustok_auth_ui::ui::leptos::hooks::{use_current_user, use_tenant, use_token};
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{Button, ButtonVariant, Size};

use crate::core::{self, LAYOUT_USAGE_AFTER, LAYOUT_USAGE_KEY, LAYOUT_USAGE_LOCALE};
use crate::{i18n::t, transport};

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
        "Review these pages after a layout change. This report does not publish or check whether a page is already up to date.",
    );
    let next = message("pages.layoutUsage.next", "Next results");
    let first = message("pages.layoutUsage.first", "Back to first results");

    let fallback_locale = default_locale.clone();
    let report = Resource::new(
        move || {
            if !allowed() {
                return None;
            }
            layout_key.get().map(|key| {
                (
                    token.get(),
                    tenant.get(),
                    key,
                    locale.get().unwrap_or_else(|| fallback_locale.clone()),
                    after.get(),
                )
            })
        },
        |request| async move {
            let Some((token, tenant, key, locale, after)) = request else {
                return Ok(None);
            };
            transport::fetch_page_template_published_usage(
                token,
                tenant,
                key.clone(),
                locale,
                after,
            )
            .await
            .map(|report| Some((key, report)))
            .map_err(|error| error.to_string())
        },
    );
    let default_locale = StoredValue::new(default_locale);
    let form_locale = move || locale.get().unwrap_or_else(|| default_locale.get_value());

    view! {
        <Show when=allowed>
            <details class="space-y-3 rounded-xl border border-border bg-card p-4" open=move || layout_key.get().is_some()>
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
                        move || report.get().map(|result| match result {
                            Err(error) => view! { <p role="alert">{format!("{}: {error}", failed.get_value())}</p> }.into_any(),
                            Ok(Some((key, page))) => {
                                let first_href = after.get().map(|_| core::layout_usage_href(&key, &page.locale, None));
                                let next_href = page.next_after.as_deref()
                                    .map(|after| core::layout_usage_href(&key, &page.locale, Some(after)));
                                if page.items.is_empty() && first_href.is_none() {
                                    view! { <p role="status">{empty.get_value()}</p> }.into_any()
                                } else {
                                    let rows = page.items.into_iter().map(|entry| {
                                        let href = format!("{}{}", workspace_path.get_value(), core::page_document_href(&entry.id, &page.locale));
                                        view! { <li><a class="text-primary underline" href=href rel="external">{entry.title}</a></li> }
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
                            Ok(None) => ().into_any(),
                        })
                    }}
                </Suspense>
            </details>
        </Show>
    }
}
