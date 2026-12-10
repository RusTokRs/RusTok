use leptos::{html, prelude::*, task::spawn_local};
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};

use crate::{
    i18n::t,
    model::{OrderFilter, SaleOrder},
    transport::{self, ImportError, Scope},
};

#[component]
pub(super) fn Orders(locale: String) -> impl IntoView {
    let details = NodeRef::<html::Details>::new();
    let opened = RwSignal::new(false);
    let summary = t(&locale, "digital-keys-orderQueue", "Orders and handoff");
    view! {
        <details class="rounded-lg border p-4" node_ref=details on:toggle=move |_| {
            if details.get_untracked().is_some_and(|element| element.open()) {
                opened.set(true);
            }
        }>
            <summary class="cursor-pointer font-medium">{summary}</summary>
            <Show when=move || opened.get()>
                <OrderList locale=locale.clone() />
            </Show>
        </details>
    }
}

#[component]
fn OrderList(locale: String) -> impl IntoView {
    let locale = StoredValue::new(locale);
    let text = move |key, fallback| locale.with_value(|locale| t(locale, key, fallback));
    let auth = use_auth();
    let token = use_token();
    let tenant = use_tenant();
    let generation = Memo::new(move |_| auth.client_scope().generation);
    let channel = RwSignal::new(String::new());
    let pending = RwSignal::new(true);
    let filter = RwSignal::new(OrderFilter {
        offset: 0,
        pending_only: true,
        sales_channel: None,
    });
    let result = RwSignal::new(None::<Result<Vec<SaleOrder>, ImportError>>);
    let revision = RwSignal::new(0_u64);
    Effect::new(move |_| {
        let scope_generation = generation.get();
        let credential = token.get();
        let workspace = tenant.get();
        let query = filter.get();
        result.set(None);
        revision.update_untracked(|epoch| *epoch = epoch.wrapping_add(1));
        let stamp = revision.get_untracked();
        if let (Some(token), Some(tenant)) = (credential, workspace) {
            let scope = Scope {
                token,
                tenant,
                locale: locale.get_value(),
            };
            spawn_local(async move {
                let page = transport::orders(&scope, &query).await;
                if revision.try_get_untracked() == Some(stamp)
                    && generation.try_get_untracked() == Some(scope_generation)
                {
                    result.set(Some(page));
                }
            });
        }
    });
    let columns = [
        ("digital-keys-invoiceNumber", "Invoice"),
        ("digital-keys-saleOrder", "Order"),
        ("digital-keys-salesChannel", "Sales channel"),
        ("digital-keys-orderReceived", "Accepted at (UTC)"),
        ("digital-keys-paidAt", "Paid at (UTC)"),
        ("digital-keys-stockStatus", "Status"),
    ];
    let button = "rounded border px-3 py-2";
    view! {
        <section class="space-y-3 pt-4">
            <form class="flex flex-wrap items-end gap-2" on:submit=move |event: leptos::ev::SubmitEvent| {
                event.prevent_default();
                filter.set(OrderFilter {
                    offset: 0,
                    pending_only: pending.get_untracked(),
                    sales_channel: rustok_ui_core::normalize_ui_text(&channel.get_untracked()),
                });
            }>
                <label class="grid gap-1">{text("digital-keys-filterChannel", "Filter by sales channel")}
                    <input class="rounded border bg-background px-3 py-2" maxlength="128"
                       prop:value=move || channel.get() on:input=move |event| channel.set(event_target_value(&event)) />
                </label>
                <label class="flex items-center gap-2">
                    <input type="checkbox" prop:checked=move || pending.get() on:change=move |event| pending.set(event_target_checked(&event)) />
                    {text("digital-keys-pendingOnly", "Awaiting issue only")}
                </label>
                <button type="submit" class=button>{text("digital-keys-find", "Find")}</button>
            </form>
            {move || match result.get() {
                None => view! { <p role="status">{text("digital-keys-loadingOrders", "Loading orders…")}</p> }.into_any(),
                Some(Err(_)) => view! { <p role="alert">{text("digital-keys-error", "Could not load orders.")}</p> }.into_any(),
                Some(Ok(orders)) => {
                    let has_next = orders.len() == 100;
                    let empty = orders.is_empty();
                    let cell = "px-3 py-2";
                    view! {
                        <Show when=move || empty>
                            <p>{text("digital-keys-noOrders", "No orders match.")}</p>
                        </Show>
                        {(!empty).then(|| view! {
                            <div class="overflow-x-auto rounded-lg border">
                                <table class="w-full text-left text-sm">
                                    <thead class="bg-muted text-muted-foreground"><tr>
                                        {columns.iter().map(|(key, fallback)| view! {
                                            <th scope="col" class=cell>{text(key, fallback)}</th>
                                        }).collect_view()}
                                    </tr></thead>
                                    <tbody class="divide-y">
                                        {orders.into_iter().map(|order| {
                                            let (key, fallback) = if order.rejected_at.is_some() {
                                                ("digital-keys-orderRejected", "Rejected")
                                            } else if order.approved_at.is_none() {
                                                ("digital-keys-orderAwaitingIssue", "Awaiting issue")
                                            } else if order.delivered_at.is_some() {
                                                ("digital-keys-handoffConfirmed", "Handoff confirmed")
                                            } else if order.delivery_started_at.is_some() {
                                                ("digital-keys-handoffFetched", "Fetched, awaiting confirmation")
                                            } else {
                                                ("digital-keys-handoffWaiting", "Awaiting pickup")
                                            };
                                            let as_time = |millis| chrono::DateTime::from_timestamp_millis(millis)
                                                .map(|date| date.format("%Y-%m-%d %H:%M").to_string());
                                            view! { <tr>
                                                <td class=cell>{order.invoice_number}</td><td class=cell>{order.order_id}</td>
                                                <td class=cell>{order.sales_channel.unwrap_or_else(|| text("digital-keys-unknownSalesChannel", "Unknown"))}</td>
                                                <td class=cell>{as_time(order.received_at)}</td>
                                                <td class=cell>{order.paid_at.and_then(as_time).unwrap_or_else(|| "—".into())}</td>
                                                <td class=cell>{text(key, fallback)}</td>
                                            </tr> }
                                        }).collect_view()}
                                    </tbody>
                                </table>
                            </div>
                        })}
                        <div class="flex gap-2">
                            <Show when=move || filter.with(|query| query.offset > 0)>
                                <button type="button" class=button on:click=move |_| filter.update(|query| query.offset = query.offset.saturating_sub(100))>
                                    {text("digital-keys-previous", "Previous page")}
                                </button>
                            </Show>
                            <Show when=move || has_next && filter.with(|query| query.offset < 100_000)>
                                <button type="button" class=button on:click=move |_| filter.update(|query| query.offset += 100)>
                                    {text("digital-keys-next", "Next page")}
                                </button>
                            </Show>
                        </div>
                    }.into_any()
                }
            }}
        </section>
    }
}
