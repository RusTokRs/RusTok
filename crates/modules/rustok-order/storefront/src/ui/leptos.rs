use leptos::prelude::*;
use rustok_auth_ui::{model::ClientAuthScope, ui::leptos::AuthContext};
use rustok_ui_core::{UiEnabledModules, UiRouteContext, encode_ui_query_pairs};

use crate::checkout_details::{CheckoutDetails, CheckoutDetailsDraft};
use crate::core::{
    OrderCheckoutActionLabels, OrderCheckoutResultData, OrderCheckoutResultLabels,
    build_order_checkout_result_view_model_with_locale, localize_status, observed_order_events,
    order_checkout_action_label, order_status_badge_style,
};
use crate::i18n::t;
use crate::transport::{
    CompleteCheckoutRequest, build_complete_checkout_request, fetch_order, fetch_orders,
};

#[component]
pub fn OrderView() -> impl IntoView {
    let auth = use_context::<AuthContext>();
    move || {
        let auth = auth.as_ref()?;
        let scope = auth.client_scope();
        if !scope.is_ready() || !auth.is_authenticated() {
            return None;
        }
        Some(view! { <ScopedOrderView auth=auth.clone() scope=scope /> })
    }
}

fn order_scope_is_current(auth: StoredValue<AuthContext>, scope: ClientAuthScope) -> bool {
    scope.is_ready()
        && auth
            .try_get_value()
            .is_some_and(|auth| auth.client_scope_untracked() == scope && auth.is_authenticated())
}

#[component]
fn ScopedOrderView(auth: AuthContext, scope: ClientAuthScope) -> impl IntoView {
    let credentials = StoredValue::new((auth.get_token(), auth.get_tenant()));
    let auth = StoredValue::new(auth);
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale = route_context.locale.clone();
    let is_ru = locale
        .as_deref()
        .map(|l| l.starts_with("ru"))
        .unwrap_or(false);

    let initial_order_id = route_context
        .subpath
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| route_context.query_value("order_id"))
        .or_else(|| route_context.query_value("id"))
        .unwrap_or("")
        .to_string();

    let (order_id, set_order_id) = signal(initial_order_id);
    let (search_input, set_search_input) = signal(String::new());
    let (copied_tracking, set_copied_tracking) = signal(false);

    let order_resource = Resource::new_blocking(
        move || order_id.get(),
        move |id| async move {
            if !order_scope_is_current(auth, scope) {
                return (id, None);
            }
            let (token, tenant) = credentials.get_value();
            let result = if id.is_empty() || id == "pending" {
                Ok(None)
            } else {
                fetch_order(id.clone(), token, tenant).await
            };
            (id, order_scope_is_current(auth, scope).then_some(result))
        },
    );

    let labels = OrderCheckoutResultLabels {
        badge: t(locale.as_deref(), "order.checkout.badge", "Order"),
        module_ownership: t(
            locale.as_deref(),
            "order.checkout.moduleOwnership",
            "Order status and checkout completion stay in order-owned UI.",
        ),
        order_status_label: t(
            locale.as_deref(),
            "order.checkout.orderStatus",
            "Order status",
        ),
    };

    view! {
        <section class="mx-auto max-w-4xl px-4 py-8 space-y-6">
            // Search / Lookup bar
            <div class="rounded-2xl border border-border bg-card p-5 shadow-xs">
                <form
                    class="flex flex-col sm:flex-row items-center gap-3"
                    on:submit=move |ev| {
                        ev.prevent_default();
                        let clean = search_input.get().trim().to_string();
                        if order_scope_is_current(auth, scope) && !clean.is_empty() {
                            set_copied_tracking.set(false);
                            set_order_id.set(clean);
                        }
                    }
                >
                    <input
                        type="text"
                        class="h-10 w-full flex-1 rounded-xl border border-border bg-background px-4 text-xs font-mono text-foreground placeholder:text-muted-foreground focus:border-primary focus:outline-none focus:ring-1 focus:ring-primary"
                        placeholder=if is_ru { "Введите номер заказа (UUID, например: a1b2c3d4...)" } else { "Enter order ID or UUID (e.g. a1b2c3d4...)" }
                        prop:value=move || search_input.get()
                        on:input=move |ev| set_search_input.set(event_target_value(&ev))
                    />
                    <button
                        type="submit"
                        class="w-full sm:w-auto inline-flex h-10 items-center justify-center rounded-xl bg-primary px-5 text-xs font-semibold text-primary-foreground hover:bg-primary/90 transition shadow-xs cursor-pointer"
                    >
                        {if is_ru { "Отследить" } else { "Track" }}
                    </button>
                </form>
            </div>

            // Order Content Display
            <Suspense fallback=move || view! {
                <div class="rounded-3xl border border-border bg-card p-8 shadow-xs animate-pulse space-y-6">
                    <div class="h-6 w-1/3 bg-muted rounded-xl"></div>
                    <div class="h-24 w-full bg-muted/50 rounded-2xl"></div>
                    <div class="h-40 w-full bg-muted/40 rounded-2xl"></div>
                </div>
            }>
                {move || {
                    let current_id = order_id.get();
                    let labels = labels.clone();
                    let loc = locale.clone();
                    if !order_scope_is_current(auth, scope) {
                        return None;
                    }
                    order_resource.get().and_then(|(id, result)| {
                        (id == current_id).then_some(result).flatten()
                    }).map(|result| match result {
                        Ok(Some(order)) => {
                            let events = observed_order_events(&order, is_ru);
                            let status_badge_cls = order_status_badge_style(&order.status);
                            let status_text = localize_status(loc.as_deref(), &order.status);
                            let details = order.parse_delivery_address();
                            let has_contact = details.as_ref().is_some_and(|details| details.has_contact());
                            let destination = details.as_ref().filter(|details| details.has_destination()).map(|details| {
                                [
                                    details.street_address.as_deref(),
                                    details.city.as_deref(),
                                    details.postal_code.as_deref(),
                                    details.country_code.as_deref(),
                                ]
                                .into_iter()
                                .flatten()
                                .collect::<Vec<_>>()
                                .join(", ")
                            });
                            let (name, email, phone, notes) = details
                                .map(|details| (details.full_name, details.email, details.phone, details.notes))
                                .unwrap_or_default();
                            let tracking = order.tracking_number.as_deref().map(str::trim).filter(|value| !value.is_empty()).map(str::to_string);
                            let carrier = order.carrier.as_deref().map(str::trim).filter(|value| !value.is_empty()).map(str::to_string);
                            let currency = order.currency_code.clone();

                            view! {
                                <article class="rounded-3xl border border-border bg-card p-6 sm:p-8 shadow-xs space-y-6">
                                    // Header
                                    <div class="flex flex-wrap items-center justify-between gap-4 border-b border-border/80 pb-5">
                                        <div>
                                            <div class="text-xs font-bold uppercase tracking-[0.18em] text-primary">
                                                {labels.badge}
                                            </div>
                                            <h3 class="mt-2 text-xl sm:text-2xl font-extrabold text-card-foreground">
                                                {format!("#{}", order.id)}
                                            </h3>
                                            <p class="mt-1 text-xs text-muted-foreground">
                                                {if is_ru { "Оформлен: " } else { "Created: " }}
                                                {order.created_at.clone()}
                                            </p>
                                        </div>
                                        <div class="flex items-center gap-2">
                                            <span class=format!("inline-flex items-center gap-1.5 rounded-full px-3.5 py-1 text-xs font-bold border {}", status_badge_cls)>
                                                {status_text}
                                            </span>
                                        </div>
                                    </div>

                                    {(!events.is_empty()).then(|| view! {
                                        <section class="space-y-3">
                                            <h4 class="text-base font-semibold">{if is_ru { "События заказа" } else { "Order events" }}</h4>
                                            <ol class="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
                                                {events.into_iter().map(|(title, date)| {
                                                    let datetime = date.clone();
                                                    view! {
                                                        <li class="rounded-xl border border-border p-3">
                                                            <div class="text-sm font-semibold">{title}</div>
                                                            <time datetime=datetime class="mt-1 block break-all text-xs text-muted-foreground">{date}</time>
                                                        </li>
                                                    }
                                                }).collect_view()}
                                            </ol>
                                        </section>
                                    })}
                                    // Order Line Items List
                                    <div class="rounded-2xl border border-border/80 bg-background/60 p-5">
                                        <h4 class="text-sm font-bold text-foreground mb-4">
                                            {if is_ru { "Состав заказа" } else { "Order Items" }}
                                            {format!(" ({})", order.line_items.len())}
                                        </h4>
                                        <div class="divide-y divide-border/60">
                                            {order.line_items.into_iter().map(|item| {
                                                let item_currency = item.currency_code.clone();
                                                view! {
                                                    <div class="py-3.5 flex items-center justify-between gap-4">
                                                        <div class="flex-1 min-w-0">
                                                            <div class="text-sm font-semibold text-foreground truncate">
                                                                {item.title}
                                                            </div>
                                                            {item.sku.map(|sku| view! {
                                                                <div class="text-[11px] text-muted-foreground font-mono">
                                                                    "SKU: " {sku}
                                                                </div>
                                                            })}
                                                        </div>
                                                        <div class="text-right shrink-0">
                                                            <div class="text-sm font-bold text-foreground">
                                                                {item.total_price} " " {item_currency}
                                                            </div>
                                                            <div class="text-xs text-muted-foreground">
                                                                {format!("{} × {}", item.quantity, item.unit_price)}
                                                            </div>
                                                        </div>
                                                    </div>
                                                }
                                            }).collect_view()}
                                        </div>
                                    </div>

                                    <div class="grid gap-4 sm:grid-cols-2">
                                        {has_contact.then(|| view! {
                                            <section class="rounded-2xl border border-border/80 bg-background/50 p-5">
                                                <h4 class="border-b border-border/60 pb-3 text-sm font-bold">
                                                    {t(loc.as_deref(), "order.details.contact", "Buyer contact")}
                                                </h4>
                                                <div class="mt-4 space-y-1 break-words text-sm">
                                                    {name.map(|value| view! { <p class="font-semibold">{value}</p> })}
                                                    {email.map(|value| view! { <p>{value}</p> })}
                                                    {phone.map(|value| view! { <p>{value}</p> })}
                                                </div>
                                            </section>
                                        })}

                                        {(destination.is_some() || carrier.is_some() || tracking.is_some()).then(|| view! {
                                            <section class="rounded-2xl border border-border/80 bg-background/50 p-5">
                                                <h4 class="border-b border-border/60 pb-3 text-sm font-bold">
                                                    {t(loc.as_deref(), "order.details.delivery", "Delivery")}
                                                </h4>
                                                <div class="mt-4 space-y-2 break-words text-sm">
                                                    {destination.map(|address| view! { <p>{address}</p> })}
                                                    {carrier.map(|carrier| view! {
                                                        <p>
                                                            {t(loc.as_deref(), "order.details.carrier", "Carrier")} ": "
                                                            <span class="font-semibold">{carrier}</span>
                                                        </p>
                                                    })}
                                                    {tracking.map(|tr| {
                                                        let tr_val = tr.clone();
                                                        view! {
                                                            <div class="flex flex-wrap items-center gap-2">
                                                                <span class="break-all font-mono text-xs font-semibold">
                                                                    {tr}
                                                                </span>
                                                                <button
                                                                    type="button"
                                                                    class="text-xs text-primary font-semibold hover:underline cursor-pointer"
                                                                    on:click=move |_| {
                                                                        if !order_scope_is_current(auth, scope) {
                                                                            return;
                                                                        }
                                                                        set_copied_tracking.set(true);
                                                                        #[cfg(target_arch = "wasm32")]
                                                                        if let Some(win) = web_sys::window() {
                                                                            let promise = win.navigator().clipboard().write_text(&tr_val);
                                                                            drop(promise);
                                                                        }
                                                                        #[cfg(not(target_arch = "wasm32"))]
                                                                        let _tr_ref = &tr_val;
                                                                    }
                                                                >
                                                                    {move || if copied_tracking.get() {
                                                                        if is_ru { "Скопировано!" } else { "Copied!" }
                                                                    } else {
                                                                        if is_ru { "Копировать" } else { "Copy" }
                                                                    }}
                                                                </button>
                                                            </div>
                                                        }
                                                    })}
                                                </div>
                                            </section>
                                        })}

                                        {notes.map(|value| view! {
                                            <section class="rounded-2xl border border-border/80 bg-background/50 p-5 sm:col-span-2">
                                                <h4 class="text-sm font-bold">
                                                    {t(loc.as_deref(), "order.details.note", "Order note")}
                                                </h4>
                                                <p class="mt-2 whitespace-pre-wrap break-words text-sm text-muted-foreground">{value}</p>
                                            </section>
                                        })}

                                        // Financial Summary
                                        <div class="rounded-2xl border border-border/80 bg-background/50 p-5 space-y-2.5">
                                            <div class="text-xs font-bold uppercase tracking-wider text-muted-foreground mb-3">
                                                {if is_ru { "Суммы заказа" } else { "Order amounts" }}
                                            </div>
                                            <div class="flex justify-between text-xs text-muted-foreground">
                                                <span>{if is_ru { "Товары:" } else { "Subtotal:" }}</span>
                                                <span>{order.subtotal_amount} " " {currency.clone()}</span>
                                            </div>
                                            <div class="flex justify-between text-xs text-muted-foreground">
                                                <span>{if is_ru { "Доставка:" } else { "Shipping:" }}</span>
                                                <span>{order.shipping_total} " " {currency.clone()}</span>
                                            </div>
                                            {if order.adjustment_total.bytes().any(|byte| matches!(byte, b'1'..=b'9')) {
                                                view! {
                                                    <div class="flex justify-between text-xs text-emerald-600">
                                                        <span>{if is_ru { "Скидки:" } else { "Adjustments:" }}</span>
                                                        <span>{order.adjustment_total} " " {currency.clone()}</span>
                                                    </div>
                                                }.into_any()
                                            } else {
                                                ().into_any()
                                            }}
                                            <div class="pt-3 border-t border-border/70 flex justify-between text-base font-extrabold text-foreground">
                                                <span>{if is_ru { "Итого:" } else { "Total:" }}</span>
                                                <span class="text-primary">{order.total_amount} " " {currency}</span>
                                            </div>
                                            {order.payment_method.map(|pm| view! {
                                                <div class="mt-2 pt-2 border-t border-border/40 text-[11px] text-muted-foreground flex justify-between">
                                                    <span>{if is_ru { "Способ оплаты:" } else { "Payment method:" }}</span>
                                                    <span class="font-semibold text-foreground uppercase">{pm}</span>
                                                </div>
                                            })}
                                        </div>
                                    </div>
                                </article>
                            }.into_any()
                        }
                        Ok(None) => {
                            if current_id.is_empty() || current_id == "pending" {
                                view! {
                                    <p class="rounded-xl border border-dashed border-border p-4 text-sm text-muted-foreground">
                                        {if is_ru { "Выберите заказ из истории или введите его номер." } else { "Choose an order from your history or enter its number." }}
                                    </p>
                                }.into_any()
                            } else {
                                view! {
                                    <div class="rounded-3xl border border-dashed border-border bg-card p-8 text-center space-y-3">
                                        <div class="text-sm font-semibold text-foreground">
                                            {if is_ru { "Заказ не найден" } else { "Order not found" }}
                                        </div>
                                        <p class="text-xs text-muted-foreground max-w-md mx-auto">
                                            {if is_ru { "Проверьте введённый номер заказа и попробуйте снова." } else { "Please check the order number and try tracking again." }}
                                        </p>
                                    </div>
                                }.into_any()
                            }
                        }
                        Err(err) => {
                            view! {
                                <div class="rounded-2xl border border-destructive/20 bg-destructive/10 p-5 text-xs text-destructive">
                                    {err.to_string()}
                                </div>
                            }.into_any()
                        }
                    })
                }}
            </Suspense>

            // Customer Orders History view embedded below
            <div class="pt-6">
                <OrdersHistoryView on_select_order=Callback::new(move |id: String| {
                    if order_scope_is_current(auth, scope) {
                        set_copied_tracking.set(false);
                        set_order_id.set(id);
                    }
                }) />
            </div>
        </section>
    }
}

#[component]
pub fn OrdersHistoryView(
    #[prop(optional)] on_select_order: Option<Callback<String>>,
) -> impl IntoView {
    let auth = use_context::<AuthContext>();
    move || {
        let auth = auth.as_ref()?;
        let scope = auth.client_scope();
        if !scope.is_ready() || !auth.is_authenticated() {
            return None;
        }
        Some(view! {
            <ScopedOrdersHistoryView auth=auth.clone() scope=scope on_select_order=on_select_order />
        })
    }
}

#[component]
fn ScopedOrdersHistoryView(
    auth: AuthContext,
    scope: ClientAuthScope,
    on_select_order: Option<Callback<String>>,
) -> impl IntoView {
    let credentials = StoredValue::new((auth.get_token(), auth.get_tenant()));
    let auth = StoredValue::new(auth);
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale = route_context.locale.clone();
    let is_ru = locale
        .as_deref()
        .map(|l| l.starts_with("ru"))
        .unwrap_or(false);

    const PAGE_SIZE: u64 = 30;
    const MAX_PAGE: u64 = i32::MAX as u64;
    let orders_base = route_context.module_route_base("orders");
    let (history_query, set_history_query) = signal(("all".to_string(), 1_u64, 0_u64));
    let orders_resource = Resource::new_blocking(
        move || history_query.get(),
        move |query| async move {
            if !order_scope_is_current(auth, scope) {
                return (query, None);
            }
            let status = (query.0 != "all").then(|| query.0.clone());
            let (token, tenant) = credentials.get_value();
            let result = fetch_orders(Some(query.1), Some(PAGE_SIZE), status, token, tenant).await;
            (query, order_scope_is_current(auth, scope).then_some(result))
        },
    );

    view! {
        <section class="rounded-3xl border border-border bg-card p-6 sm:p-8 shadow-xs space-y-6">
            <div class="flex flex-col sm:flex-row sm:items-center sm:justify-between gap-4 border-b border-border/80 pb-5">
                <div>
                    <h3 class="text-xl font-extrabold text-card-foreground">
                        {if is_ru { "История заказов" } else { "Order History" }}
                    </h3>
                    <p class="mt-1 text-xs text-muted-foreground">
                        {if is_ru { "Список ваших недавних покупок и их статусы" } else { "Your recent purchases and fulfillment status" }}
                    </p>
                </div>

                // Filter tabs
                <div class="flex flex-wrap gap-1.5 p-1 rounded-xl bg-muted/40 border border-border/60">
                    {["all", "pending", "confirmed", "paid", "shipped", "delivered", "cancelled"].into_iter().map(|status| {
                        let label = match status {
                            "all" => if is_ru { "Все" } else { "All" },
                            "pending" => if is_ru { "Ожидают" } else { "Pending" },
                            "confirmed" => if is_ru { "Подтверждены" } else { "Confirmed" },
                            "paid" => if is_ru { "Оплачены" } else { "Paid" },
                            "shipped" => if is_ru { "В пути" } else { "Shipped" },
                            "delivered" => if is_ru { "Доставлены" } else { "Delivered" },
                            "cancelled" => if is_ru { "Отменены" } else { "Cancelled" },
                            _ => status,
                        };

                        view! {
                            <button
                                type="button"
                                class=move || {
                                    if history_query.get().0 == status {
                                        "px-3 py-1 text-xs font-bold rounded-lg bg-background text-foreground shadow-xs transition cursor-pointer"
                                    } else {
                                        "px-3 py-1 text-xs font-semibold rounded-lg text-muted-foreground hover:text-foreground transition cursor-pointer"
                                    }
                                }
                                aria-pressed=move || (history_query.get().0 == status).to_string()
                                on:click=move |_| {
                                    if order_scope_is_current(auth, scope) && history_query.get_untracked().0 != status {
                                        set_history_query.set((status.to_string(), 1, 0));
                                    }
                                }
                            >
                                {label}
                            </button>
                        }
                    }).collect_view()}
                </div>
            </div>

            // Orders List
            <Suspense fallback=move || view! {
                <div class="space-y-3">
                    <div class="h-16 w-full rounded-2xl bg-muted/40 animate-pulse"></div>
                    <div class="h-16 w-full rounded-2xl bg-muted/40 animate-pulse"></div>
                </div>
            }>
                {move || {
                    let on_select = on_select_order;
                    let loc = locale.clone();
                    if !order_scope_is_current(auth, scope) {
                        return None;
                    }
                    let orders_base = orders_base.clone();
                    orders_resource.get().and_then(|(query, result)| {
                        (query == history_query.get()).then_some(result).flatten()
                    }).map(|res| match res {
                        Ok(data) if data.page == history_query.get().1 && data.per_page == PAGE_SIZE => {
                            let (tab, page, _) = history_query.get();
                            let previous_tab = tab.clone();
                            let has_previous = page > 1;
                            let has_next = data.has_next && page < MAX_PAGE;
                            let contents = if data.items.is_empty() {
                                view! {
                                    <div class="rounded-2xl border border-dashed border-border/80 p-8 text-center">
                                        <div class="text-sm font-semibold text-foreground">
                                            {if is_ru { "Заказов не найдено" } else { "No orders found" }}
                                        </div>
                                        <p class="text-xs text-muted-foreground mt-1">
                                            {if is_ru { "В этой категории пока нет заказов" } else { "No orders match the selected status filter." }}
                                        </p>
                                    </div>
                                }.into_any()
                            } else {
                                view! {
                                    <div class="space-y-3">
                                        {data.items.into_iter().map(|item| {
                                            let id = item.id.clone();
                                            let id_for_click = id.clone();
                                            let badge_cls = order_status_badge_style(&item.status);
                                            let status_str = localize_status(loc.as_deref(), &item.status);
                                            let currency = item.currency_code.clone();
                                            let items_count = item.line_items.len();

                                            view! {
                                                <div class="p-4 rounded-2xl border border-border/80 bg-background/60 hover:border-primary/40 transition flex flex-col sm:flex-row sm:items-center sm:justify-between gap-3">
                                                    <div>
                                                        <div class="flex items-center gap-2">
                                                            <span class="text-xs font-mono font-bold text-foreground">
                                                                {format!("#{}", id)}
                                                            </span>
                                                            <span class=format!("inline-flex rounded-full px-2.5 py-0.5 text-[10px] font-bold border {}", badge_cls)>
                                                                {status_str}
                                                            </span>
                                                        </div>
                                                        <div class="text-xs text-muted-foreground mt-1">
                                                            {item.created_at} " • "
                                                            {format!("{} {}", items_count, if is_ru { "поз." } else { "items" })}
                                                        </div>
                                                    </div>

                                                    <div class="flex items-center justify-between sm:justify-end gap-4 shrink-0">
                                                        <div class="text-sm font-bold text-foreground">
                                                            {item.total_amount} " " {currency}
                                                        </div>
                                                        {if let Some(cb) = on_select {
                                                            let id_sel = id_for_click.clone();
                                                            view! {
                                                                <button
                                                                    type="button"
                                                                    class="inline-flex items-center rounded-xl bg-primary/10 border border-primary/25 px-3 py-1 text-xs font-semibold text-primary hover:bg-primary/20 transition cursor-pointer"
                                                                    on:click=move |_| {
                                                                        if order_scope_is_current(auth, scope) {
                                                                            cb.run(id_sel.clone());
                                                                        }
                                                                    }
                                                                >
                                                                    {if is_ru { "Детали" } else { "Details" }}
                                                                </button>
                                                            }.into_any()
                                                        } else {
                                                            view! {
                                                                <a
                                                                    href=format!("{orders_base}?{}", encode_ui_query_pairs(&[("order_id", id_for_click.as_str())]))
                                                                    class="inline-flex items-center rounded-xl bg-primary/10 border border-primary/25 px-3 py-1 text-xs font-semibold text-primary hover:bg-primary/20 transition"
                                                                >
                                                                    {if is_ru { "Детали" } else { "Details" }}
                                                                </a>
                                                            }.into_any()
                                                        }}
                                                    </div>
                                                </div>
                                            }
                                        }).collect_view()}
                                    </div>
                                }.into_any()
                            };
                            view! {
                                {contents}
                                {(has_previous || has_next).then(|| view! {
                                    <nav aria-label=if is_ru { "Страницы заказов" } else { "Order pages" }
                                        class="mt-6 flex flex-wrap items-center justify-center gap-3 border-t border-border pt-4 text-sm">
                                        <button type="button" disabled=!has_previous
                                            class="rounded-lg border border-border px-3 py-2 disabled:opacity-50"
                                            on:click=move |_| {
                                                if has_previous && order_scope_is_current(auth, scope) {
                                                    let (active_tab, active_page, _) = history_query.get_untracked();
                                                    if active_tab == previous_tab && active_page == page {
                                                        set_history_query.set((active_tab, page - 1, 0));
                                                    }
                                                }
                                            }>
                                            {if is_ru { "Назад" } else { "Previous" }}
                                        </button>
                                        <span aria-current="page">{format!("{} {page}", if is_ru { "Страница" } else { "Page" })}</span>
                                        <button type="button" disabled=!has_next
                                            class="rounded-lg border border-border px-3 py-2 disabled:opacity-50"
                                            on:click=move |_| {
                                                if has_next && order_scope_is_current(auth, scope) {
                                                    let (active_tab, active_page, _) = history_query.get_untracked();
                                                    if active_tab == tab && active_page == page {
                                                        set_history_query.set((active_tab, page + 1, 0));
                                                    }
                                                }
                                            }>
                                            {if is_ru { "Дальше" } else { "Next" }}
                                        </button>
                                    </nav>
                                })}
                            }.into_any()
                        }
                        _ => view! {
                            <div role="alert" class="space-y-3 rounded-xl border border-destructive/50 bg-card p-5 text-sm">
                                <p>{if is_ru { "Не удалось загрузить историю заказов." } else { "Could not load order history." }}</p>
                                <button type="button" class="rounded-lg border border-border px-3 py-2"
                                    on:click=move |_| {
                                        if order_scope_is_current(auth, scope) {
                                            set_history_query.update(|query| query.2 = query.2.wrapping_add(1));
                                        }
                                    }>
                                    {if is_ru { "Повторить" } else { "Retry" }}
                                </button>
                            </div>
                        }.into_any()
                    })
                }}
            </Suspense>
        </section>
    }
}

#[component]
pub fn OrderCheckoutResultCard(
    result: OrderCheckoutResultData,
    labels: OrderCheckoutResultLabels,
) -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let view_model = build_order_checkout_result_view_model_with_locale(
        result,
        &labels,
        route_context.locale.as_deref(),
    );
    let order_id = view_model.order_id.clone();
    let is_placeholder = order_id == "pending" || order_id.is_empty();

    view! {
        <article class="mt-6 rounded-3xl border border-border bg-card p-6 sm:p-8 shadow-xs">
            <div class="flex flex-wrap items-center justify-between gap-4 border-b border-border/80 pb-5">
                <div>
                    <div class="text-xs font-bold uppercase tracking-[0.18em] text-primary">
                        {labels.badge}
                    </div>
                    <h3 class="mt-2 text-xl sm:text-2xl font-extrabold text-card-foreground">
                        {if is_placeholder {
                            "Order Tracking".to_string()
                        } else {
                            format!("#{order_id}")
                        }}
                    </h3>
                    <p class="mt-1 text-xs text-muted-foreground">
                        {view_model.module_ownership}
                    </p>
                </div>
                <div class="flex items-center gap-2">
                    <span class="inline-flex items-center gap-1.5 rounded-full px-3 py-1 text-xs font-bold bg-primary/10 text-primary">
                        {view_model.order_status_label.clone()}: " " {view_model.order_status.clone()}
                    </span>
                </div>
            </div>

            <div class="mt-6">
                <div class="grid grid-cols-1 gap-3 sm:grid-cols-5">
                    {view_model.steps.into_iter().map(|step| {
                        let is_active = step.active;
                        let is_completed = step.completed;
                        let card_class = if is_active {
                            "flex flex-col p-4 rounded-2xl border border-primary bg-primary/5 ring-1 ring-primary shadow-xs"
                        } else if is_completed {
                            "flex flex-col p-4 rounded-2xl border border-border/80 bg-background/60"
                        } else {
                            "flex flex-col p-4 rounded-2xl border border-border/40 bg-muted/20 opacity-60"
                        };
                        let badge_class = if is_completed || is_active {
                            "flex h-7 w-7 items-center justify-center rounded-xl bg-primary text-primary-foreground text-xs font-bold"
                        } else {
                            "flex h-7 w-7 items-center justify-center rounded-xl bg-muted text-muted-foreground text-xs font-bold"
                        };

                        view! {
                            <div class=card_class>
                                <div class="flex items-center justify-between mb-2">
                                    <div class=badge_class>
                                        {if is_completed { "✓" } else { "●" }}
                                    </div>
                                    <span class="text-[10px] font-bold text-muted-foreground">
                                        {format!("0{}", step.step)}
                                    </span>
                                </div>
                                <div class="text-sm font-bold text-foreground">
                                    {step.title}
                                </div>
                                <div class="mt-1 text-xs text-muted-foreground">
                                    {step.description}
                                </div>
                            </div>
                        }
                    }).collect_view()}
                </div>
            </div>

        </article>
    }
}

/// Receipt facts from the completed Order response. This does not infer a delivery date,
/// send mail, or report payment capture.
#[component]
pub fn OrderCheckoutReceipt(
    order_id: String,
    order_status: String,
    total_amount: String,
    currency_code: String,
) -> impl IntoView {
    let route = use_context::<UiRouteContext>().unwrap_or_default();
    let locale = route.locale.as_deref();
    let status = localize_status(locale, &order_status);
    let modules = use_context::<UiEnabledModules>();
    let auth = use_context::<AuthContext>();
    let order_href = (modules
        .as_ref()
        .is_some_and(|modules| modules.0.contains("order"))
        && auth.is_some_and(|auth| auth.is_authenticated()))
    .then(|| {
        format!(
            "{}?{}",
            route.module_route_base("orders"),
            encode_ui_query_pairs(&[("order_id", order_id.as_str())]),
        )
    });
    let catalog_href = modules
        .is_some_and(|modules| modules.0.contains("product"))
        .then(|| route.module_route_base("products"));
    let title = t(locale, "order-receipt-title", "Order created");
    let number_label = t(locale, "order-receipt-number", "Order number");
    let status_label = t(locale, "order-receipt-status", "Order status");
    let total_label = t(locale, "order-receipt-total", "Order total");
    let order_link = t(locale, "order-receipt-track", "View order");
    let catalog_link = t(locale, "order-receipt-catalog", "Continue shopping");
    view! {
        <article class="rounded-2xl border border-border bg-card p-5 sm:p-8">
            <header class="border-b border-border pb-5">
                <h3 class="text-2xl font-bold text-foreground">
                    {title}
                </h3>
            </header>
            <dl class="mt-5 grid gap-5 sm:grid-cols-2">
                <div class="min-w-0">
                    <dt class="text-sm text-muted-foreground">{number_label}</dt>
                    <dd class="break-all font-mono text-sm text-foreground">{order_id}</dd>
                </div>
                <div>
                    <dt class="text-sm text-muted-foreground">{status_label}</dt>
                    <dd class="text-foreground">{status}</dd>
                </div>
                <div>
                    <dt class="text-sm text-muted-foreground">{total_label}</dt>
                    <dd class="font-semibold tabular-nums text-foreground">{total_amount}" "{currency_code}</dd>
                </div>
            </dl>
            <div class="mt-6 flex flex-wrap gap-3 border-t border-border pt-5">
                {order_href.map(|href| view! {
                    <a class="inline-flex min-h-11 items-center rounded-lg bg-primary px-4 text-sm font-semibold text-primary-foreground hover:bg-primary/90" href=href>{order_link}</a>
                })}
                {catalog_href.map(|href| view! {
                    <a class="inline-flex min-h-11 items-center rounded-lg border border-border px-4 text-sm font-semibold text-foreground hover:bg-accent" href=href>{catalog_link}</a>
                })}
            </div>
        </article>
    }
}

#[component]
fn CheckoutDetailInput(
    id: &'static str,
    label: String,
    input_type: &'static str,
    autocomplete: &'static str,
    max_length: u16,
    required: bool,
    disabled: Signal<bool>,
    value: Signal<String>,
    on_input: Callback<String>,
) -> impl IntoView {
    view! {
        <label for=id class="space-y-1 text-sm">
            <span class="block font-medium text-foreground">
                {label}
                {required.then(|| view! { <span aria-hidden="true" class="ms-1 text-destructive">"*"</span> })}
            </span>
            <input
                id=id
                type=input_type
                autocomplete=autocomplete
                maxlength=max_length
                required=required
                disabled=move || disabled.get()
                prop:value=move || value.get()
                on:input=move |event| on_input.run(event_target_value(&event))
                class="h-10 w-full rounded-lg border border-input bg-background px-3 text-sm focus-visible:outline-2 focus-visible:outline-ring"
            />
        </label>
    }
}

#[component]
pub fn OrderCheckoutDetailsFields(
    draft: RwSignal<CheckoutDetailsDraft>,
    requires_shipping: bool,
    disabled: Signal<bool>,
) -> impl IntoView {
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let label = |key, fallback| t(locale.as_deref(), key, fallback);
    macro_rules! detail_input {
        ($field:ident, $id:literal, $key:literal, $fallback:literal, $kind:literal, $complete:literal, $max:literal, $required:literal) => {
            view! {
                <CheckoutDetailInput
                    id=$id label=label($key, $fallback) input_type=$kind autocomplete=$complete
                    max_length=$max required=$required disabled
                    value=Signal::derive(move || draft.with(|draft| draft.$field.clone()))
                    on_input=Callback::new(move |value| draft.update(|draft| draft.$field = value))
                />
            }
        };
    }
    view! {
        <section class="mt-6 space-y-4 rounded-xl border border-border bg-card p-4 sm:p-5">
            <h4 class="font-semibold text-foreground">{label("order-checkout-contact", "Contact details")}</h4>
            <div class="grid gap-3 sm:grid-cols-2">
                {detail_input!(full_name, "order-buyer-name", "order-checkout-name", "Full name", "text", "name", 120, true)}
                {detail_input!(email, "order-buyer-email", "order-checkout-email", "Email", "email", "email", 254, true)}
                {detail_input!(phone, "order-buyer-phone", "order-checkout-phone", "Phone number", "tel", "tel", 64, true)}
            </div>
            {requires_shipping.then(|| view! {
                <div class="space-y-3 border-t border-border pt-4">
                    <h4 class="font-semibold text-foreground">{label("order-checkout-address", "Delivery address")}</h4>
                    <div class="grid gap-3 sm:grid-cols-2">
                        {detail_input!(city, "order-buyer-city", "order-checkout-city", "City", "text", "address-level2", 100, true)}
                        {detail_input!(street_address, "order-buyer-street", "order-checkout-street", "Street address and apartment", "text", "street-address", 200, true)}
                        {detail_input!(postal_code, "order-buyer-postal", "order-checkout-postal", "Postal code", "text", "postal-code", 24, false)}
                        {detail_input!(notes, "order-buyer-notes", "order-checkout-notes", "Order notes", "text", "off", 500, false)}
                    </div>
                </div>
            })}
        </section>
    }
}

#[component]
pub fn OrderCheckoutCompleteButton(
    cart_id: String,
    busy: ReadSignal<bool>,
    labels: OrderCheckoutActionLabels,
    on_complete_checkout: Callback<CompleteCheckoutRequest>,
    details: Signal<Option<CheckoutDetails>>,
    retry: Signal<bool>,
) -> impl IntoView {
    // Build once per component instance so network retries reuse the exact same
    // checkout idempotency key instead of opening a second operation.
    let request = build_complete_checkout_request(cart_id);
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let retry_label = t(
        locale.as_deref(),
        "order-checkout-retry",
        "Retry the same submission",
    );
    view! {
        <button
            type="button"
            class="inline-flex items-center justify-center rounded-full border border-primary bg-primary px-4 py-2 text-sm font-medium text-primary-foreground transition hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-60 md:col-span-2"
            disabled=move || busy.get() || (!retry.get() && details.get().is_none())
            on:click={
                let request = request.clone();
                move |_| {
                    if busy.get_untracked() {
                        return;
                    }
                    let mut request = request.clone();
                    request.details = details.get_untracked();
                    if retry.get_untracked() || request.details.is_some() {
                        on_complete_checkout.run(request);
                    }
                }
            }
        >
            {move || if retry.get() && !busy.get() {
                retry_label.clone()
            } else {
                order_checkout_action_label(busy.get(), &labels)
            }}
        </button>
    }
}
