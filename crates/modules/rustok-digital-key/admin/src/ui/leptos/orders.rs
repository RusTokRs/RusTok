use leptos::{html, prelude::*, task::spawn_local};
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_grid_leptos::{DataGrid, GridColumnDef, GridCursorPagination};

use crate::{
    core::order_status,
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
        ("invoiceNumber", "digital-keys-invoiceNumber", "Invoice"),
        ("saleOrder", "digital-keys-saleOrder", "Order"),
        ("salesChannel", "digital-keys-salesChannel", "Sales channel"),
        (
            "orderReceived",
            "digital-keys-orderReceived",
            "Accepted at (UTC)",
        ),
        ("paidAt", "digital-keys-paidAt", "Paid at (UTC)"),
        ("stockStatus", "digital-keys-stockStatus", "Status"),
    ]
    .into_iter()
    .map(|(id, key, fallback)| GridColumnDef::new(id, text(key, fallback)).not_sortable())
    .collect::<Vec<_>>();
    let columns = StoredValue::new(columns);
    let render_cell = Callback::new(move |(order, column): (SaleOrder, String)| {
        let locale = locale.get_value();
        order_cell(order, &column, &locale).into_any()
    });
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
                    let offset = filter.with_untracked(|query| query.offset);
                    let navigation = GridCursorPagination {
                        on_previous: (offset > 0).then(|| Callback::new(move |()| {
                            filter.update(|query| query.offset = offset.saturating_sub(100));
                        })),
                        on_next: (orders.len() == 100 && offset < 100_000).then(|| Callback::new(move |()| {
                            filter.update(|query| query.offset = offset + 100);
                        })),
                    };
                    view! {
                        <DataGrid
                            columns=columns.get_value()
                            data=RwSignal::new(orders).into()
                            key_fn=|order: &SaleOrder| order.id.clone()
                            cell_renderer=render_cell
                            empty_message=text("digital-keys-noOrders", "No orders match.")
                            aria_label=text("digital-keys-orderQueue", "Orders and handoff")
                            cursor_pagination=navigation
                        />
                    }.into_any()
                }
            }}
        </section>
    }
}

fn order_cell(order: SaleOrder, column: &str, locale: &str) -> String {
    let as_time = |millis| {
        chrono::DateTime::from_timestamp_millis(millis)
            .map(|date| date.format("%Y-%m-%d %H:%M").to_string())
    };
    match column {
        "invoiceNumber" => order.invoice_number,
        "saleOrder" => order.order_id,
        "salesChannel" => order
            .sales_channel
            .unwrap_or_else(|| t(locale, "digital-keys-unknownSalesChannel", "Unknown")),
        "orderReceived" => as_time(order.received_at).unwrap_or_default(),
        "paidAt" => order
            .paid_at
            .and_then(as_time)
            .unwrap_or_else(|| "—".into()),
        "stockStatus" => {
            let (key, fallback) = order_status(&order);
            t(locale, key, fallback)
        }
        _ => String::new(),
    }
}
