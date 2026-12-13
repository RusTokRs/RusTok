use leptos::{html, prelude::*, task::spawn_local};
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_grid_leptos::{DataGrid, GridColumnDef, GridCursorPagination};
use rustok_ui_leptos::{Button, Checkbox, Input};

use crate::{
    core::order_status,
    i18n::t,
    model::{Decision, OrderDetails, OrderFilter, SaleOrder},
    transport::{self, ImportError, Scope},
};

#[component]
pub(super) fn Orders(
    locale: String,
    can_decide: bool,
    stock_changed: Callback<()>,
    refresh: RwSignal<u64>,
) -> impl IntoView {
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
                <OrderList locale=locale.clone() can_decide=can_decide stock_changed=stock_changed refresh=refresh />
            </Show>
        </details>
    }
}

#[component]
fn OrderList(
    locale: String,
    can_decide: bool,
    stock_changed: Callback<()>,
    refresh: RwSignal<u64>,
) -> impl IntoView {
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
    let selected = RwSignal::new(None::<uuid::Uuid>);
    let notice = RwSignal::new(None::<Decision>);
    let decided = Callback::new(move |decision| {
        selected.set(None);
        notice.set(Some(decision));
        filter.update(|f| f.offset = 0);
        stock_changed.run(());
    });
    let result = RwSignal::new(None::<Result<Vec<SaleOrder>, ImportError>>);
    let revision = RwSignal::new(0_u64);
    Effect::new(move |_| {
        let scope_generation = generation.get();
        let credential = token.get();
        let workspace = tenant.get();
        refresh.track();
        selected.set(None);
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
        if column == "invoiceNumber"
            && let Ok(id) = uuid::Uuid::parse_str(&order.id)
        {
            let review = format!(
                "{} {}",
                text("digital-keys-review", "Review order"),
                order.invoice_number
            );
            return view! { <Button aria_label=review on_click=Box::new(move || { notice.set(None); selected.set(Some(id)); })>{order.invoice_number}</Button> }.into_any();
        }
        order_cell(order, &column, &locale).into_any()
    });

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
                    <Input value=channel.read_only() set_value=channel.write_only() attr:maxlength="128" />
                </label>
                <label class="flex items-center gap-2">
                    <Checkbox checked=pending.read_only() set_checked=pending.write_only() />
                    {text("digital-keys-pendingOnly", "Awaiting issue only")}
                </label>
                <Button r#type="submit">{text("digital-keys-find", "Find")}</Button>
            </form>
            {move || notice.get().map(|decision| view! {
                <p role="status">{match decision {
                    Decision::Approve => text("digital-keys-issued","Issued"),
                    Decision::Reject => text("digital-keys-orderRejected","Rejected"),
                }}</p>
            })}
            {move || selected.get().map(|id| view! {
                <OrderReview id=id locale=locale.get_value() can_decide=can_decide decided=decided close=Callback::new(move |()| selected.set(None)) />
            })}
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
    let as_time = |millis| crate::core::utc_time(locale, Some(millis));
    match column {
        "invoiceNumber" => order.invoice_number,
        "saleOrder" => order.order_id,
        "salesChannel" => order
            .sales_channel
            .unwrap_or_else(|| t(locale, "digital-keys-unknownSalesChannel", "Unknown")),
        "orderReceived" => as_time(order.received_at),
        "paidAt" => order.paid_at.map(as_time).unwrap_or_else(|| "—".into()),
        "stockStatus" => {
            let (key, fallback) = order_status(&order);
            t(locale, key, fallback)
        }
        _ => String::new(),
    }
}

#[component]
fn OrderReview(
    id: uuid::Uuid,
    locale: String,
    can_decide: bool,
    decided: Callback<Decision>,
    close: Callback<()>,
) -> impl IntoView {
    let token = use_token();
    let tenant = use_tenant();
    let auth = use_auth();
    let generation = Memo::new(move |_| auth.client_scope().generation);
    let locale = StoredValue::new(locale);
    let text = move |key, fallback| locale.with_value(|locale| t(locale, key, fallback));
    let detail = RwSignal::new(None::<Result<OrderDetails, ImportError>>);
    let decision = RwSignal::new(None::<Decision>);
    let busy = RwSignal::new(false);
    let failure = RwSignal::new(None::<ImportError>);
    let reload = RwSignal::new(0_u64);
    let scope = move || {
        Some(Scope {
            token: token.try_get_untracked().flatten()?,
            tenant: tenant.try_get_untracked().flatten()?,
            locale: locale.try_get_value()?,
        })
    };
    let current = move |stamp, scope: &Scope| {
        generation.try_get_untracked() == Some(stamp)
            && tenant.try_get_untracked().flatten().as_ref() == Some(&scope.tenant)
            && token.try_get_untracked().flatten().as_ref() == Some(&scope.token)
    };
    Effect::new(move |_| {
        let stamp = generation.get();
        let revision = reload.get();
        token.track();
        tenant.track();
        detail.set(None);
        decision.set(None);
        if let Some(scope) = scope() {
            spawn_local(async move {
                let order = transport::order_details(&scope, id).await;
                if current(stamp, &scope) && reload.try_get_untracked() == Some(revision) {
                    detail.set(Some(order));
                }
            });
        }
    });
    let confirm = move || {
        let (Some(scope), Some(choice)) = (scope(), decision.get_untracked()) else {
            return;
        };
        if busy.get_untracked()
            || !can_decide
            || !detail.with_untracked(
                |v| matches!(v,Some(Ok(order)) if crate::core::pending_order(&order.order)),
            )
        {
            return;
        }
        let stamp = generation.get_untracked();
        busy.set(true);
        failure.set(None);
        spawn_local(async move {
            let result = transport::decide(&scope, id, choice).await;
            if !current(stamp, &scope) {
                return;
            }
            busy.set(false);
            match result {
                Ok(()) => decided.run(choice),
                Err(error) => {
                    failure.set(Some(error));
                    reload.update(|n| *n = n.wrapping_add(1));
                }
            }
        });
    };
    view! {
        <section class="grid gap-3 rounded-lg border p-4" aria-busy=move || busy.get()>
            <h3 class="font-medium">{text("digital-keys-receiptId", "Issue receipt ID")} " · " {id.to_string()}</h3>
            {move || failure.get().map(|error| view! {
                <p role="alert">{match error {
                    ImportError::Insufficient => text("digital-keys-insufficient","Insufficient stock."),
                    ImportError::Denied => text("digital-keys-denied","Permission denied."),
                    _ => text("digital-keys-decisionFailed","Check the current order status."),
                }}</p>
            })}
            {move || match detail.get() {
                None => view! { <p role="status">{text("digital-keys-loadingOrders","Loading orders…")}</p> }.into_any(),
                Some(Err(_)) => view! { <p role="alert">{text("digital-keys-error","Could not load order.")}</p> }.into_any(),
                Some(Ok(detail)) => {
                    let order = detail.order;
                    let (key,fallback) = order_status(&order);
                    let pending = crate::core::pending_order(&order);
                    view! {
                        <p>{text("digital-keys-saleStore","Store")} " " {detail.store_id}
                            " · " {text("digital-keys-saleOrder","Order")} " " {order.order_id}
                            " · " {text("digital-keys-invoiceNumber","Invoice")} " " {order.invoice_number}
                            " · " {text(key,fallback)}</p>
                        <ul>{detail.lines.into_iter().map(|line| view! {
                            <li>{text("digital-keys-lineId","Invoice line ID")} " " {line.line_id} " · " {line.pool} " × " {line.quantity}</li>
                        }).collect_view()}</ul>
                        {(can_decide && pending).then(|| view! {
                            {move || if let Some(choice) = decision.get() {
                                view! {
                                    <p>{match choice {
                                        Decision::Approve => text("digital-keys-confirmApprove","Verify the payment and buyer."),
                                        Decision::Reject => text("digital-keys-confirmReject","Permanently reject this order?"),
                                    }}</p>
                                    <div class="flex gap-2">
                                        <Button loading=busy on_click=Box::new(confirm)>{text("digital-keys-confirm","Confirm")}</Button>
                                        <Button disabled=busy on_click=Box::new(move || decision.set(None))>{text("digital-keys-cancelImport","Cancel")}</Button>
                                    </div>
                                }.into_any()
                            } else {
                                view! {
                                    <div class="flex gap-2">
                                        <Button on_click=Box::new(move || decision.set(Some(Decision::Approve)))>{text("digital-keys-approve","Issue keys")}</Button>
                                        <Button on_click=Box::new(move || decision.set(Some(Decision::Reject)))>{text("digital-keys-reject","Reject order")}</Button>
                                    </div>
                                }.into_any()
                            }}
                        })}
                    }.into_any()
                }
            }}
            <Button class="justify-self-start" disabled=busy on_click=Box::new(move || close.run(()))>{text("digital-keys-close","Close")}</Button>
        </section>
    }
}
