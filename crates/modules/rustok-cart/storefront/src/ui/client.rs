//! One mounted Cart owner for the header, drawer, landing bridge and Product buyer.

use leptos::prelude::*;
use leptos::task::spawn_local;
use rustok_ui_core::{UiRouteContext, encode_ui_query_pairs};
use rustok_ui_leptos::{Dialog, DialogContent, DialogTitle};

use super::bridge::DrawerVisibility;
use super::buyer::{BuyerCartController, CartCapability, use_buyer_cart};
use crate::core::{BuyerCartLineAction, BuyerCartPhase, buyer_cart_badge, checkout_href};
use crate::i18n::t;

#[derive(Clone)]
struct Labels {
    cart: String,
    title: String,
    no_reference: String,
    empty: String,
    view_cart: String,
    checkout: String,
    decrease: String,
    remove: String,
    inspect: String,
    reset: String,
    unknown: String,
    total: String,
    pending: String,
    subtotal: String,
    discount: String,
    shipping: String,
    shipping_calculated: String,
    unit_price: String,
    continue_shopping: String,
    empty_subtitle: String,
}

fn labels(locale: Option<&str>) -> Labels {
    Labels {
        cart: t(locale, "cart-trigger-label", "Cart"),
        title: t(locale, "cart-drawer-title", "Shopping Cart"),
        no_reference: t(
            locale,
            "cart-drawer-noReference",
            "No cart is selected yet.",
        ),
        empty: t(locale, "cart-drawer-empty", "Your cart is empty"),
        view_cart: t(locale, "cart-drawer-viewCart", "View cart"),
        checkout: t(locale, "cart-drawer-checkout", "Proceed to Checkout"),
        decrease: t(locale, "cart-drawer-decrease", "Decrease quantity"),
        remove: t(locale, "cart-drawer-remove", "Remove item"),
        inspect: t(locale, "cart-drawer-inspect", "Inspect cart"),
        reset: t(locale, "cart-drawer-resetReference", "Reset cart reference"),
        unknown: t(locale, "cart-count-unknown", "Cart count is unknown"),
        total: t(locale, "cart-drawer-total", "Total"),
        pending: t(locale, "cart-items-pending", "Updating…"),
        subtotal: t(locale, "cart-drawer-subtotal", "Subtotal"),
        discount: t(locale, "cart-drawer-discount", "Discount"),
        shipping: t(locale, "cart-drawer-shipping", "Shipping"),
        shipping_calculated: t(
            locale,
            "cart-drawer-shippingCalculated",
            "Calculated at checkout",
        ),
        unit_price: t(locale, "cart-drawer-unitPrice", "Price per unit"),
        continue_shopping: t(locale, "cart-drawer-continueShopping", "Continue Shopping"),
        empty_subtitle: t(
            locale,
            "cart-drawer-emptySubtitle",
            "Explore our catalog to find products and curated bundles",
        ),
    }
}

/// The host supplies tenant, locale, policy and URL persistence. Both the landing controls and
/// Product use the resulting controller; no independent drawer resource can bypass its fences.
#[component]
pub fn CartClient(
    cart_id: Option<String>,
    locale: Option<String>,
    tenant_slug: String,
    capability: CartCapability,
    persist_reference: Callback<Option<String>, bool>,
    persist_selection: Callback<String, Option<String>>,
    on_ready: Callback<BuyerCartController>,
    #[prop(default = true)] show_header: bool,
    #[prop(optional)] checkout_route: Option<String>,
) -> impl IntoView {
    let source = use_context::<rustok_auth_ui::ui::leptos::AuthContext>()
        .map(|auth| auth.scope_source().to_string())
        .unwrap_or_default();
    let controller = use_buyer_cart(
        cart_id,
        locale.clone(),
        tenant_slug,
        capability,
        persist_reference,
        persist_selection,
    );
    let drawer = DrawerVisibility::new();
    let checkout_route = StoredValue::new(checkout_route);
    let controller = controller
        .with_drawer_opener(Callback::new(move |_| drawer.set(true)))
        .with_checkout_route(checkout_route);
    if !super::bridge::install(controller, drawer, source) {
        capability.fail_closed();
    }
    on_ready.run(controller);
    let labels = StoredValue::new(labels(locale.as_deref()));
    let locale = StoredValue::new(locale);
    let change_open = Callback::new(move |next: bool| {
        if !next || controller.context_ready() {
            drawer.set(next);
        }
    });
    let visible = Signal::derive(move || drawer.open.get() && controller.context_ready());
    view! {
        <Dialog open=visible on_open_change=change_open>
            {move || capability.get().enabled.then(|| view! {
                <div class="inline-flex items-center">
                    {show_header.then(|| view! { <CartTrigger controller drawer labels floating=false /> })}
                    <CartTrigger controller drawer labels floating=true />
                </div>
            })}
            <DialogContent id="rustok-cart-dialog" aria_labelledby="rustok-cart-dialog-title" class="left-auto! right-0! top-0! h-dvh max-w-md! translate-x-0! translate-y-0! flex! flex-col gap-0! overflow-hidden rounded-none! p-0!">
                <header class="flex min-h-16 shrink-0 items-center border-b border-border px-4 pe-14 sm:px-6 sm:pe-14">
                    <DialogTitle id="rustok-cart-dialog-title">{labels.get_value().title}</DialogTitle>
                </header>
                <CartContents controller locale labels checkout_route on_open_change=change_open />
            </DialogContent>
        </Dialog>
    }
}

#[component]
fn CartTrigger(
    controller: BuyerCartController,
    drawer: DrawerVisibility,
    labels: StoredValue<Labels>,
    floating: bool,
) -> impl IntoView {
    let class = if floating {
        "fixed bottom-6 right-6 z-40 inline-flex h-14 items-center gap-2 rounded-2xl bg-primary px-4 text-primary-foreground shadow-xl disabled:opacity-50"
    } else {
        "inline-flex h-9 items-center gap-2 rounded-xl border border-border px-3 text-xs font-semibold disabled:opacity-50"
    };
    view! {
        <button type="button" class=class disabled=move || !controller.context_ready()
            aria-haspopup="dialog" aria-controls="rustok-cart-dialog"
            aria-expanded=move || drawer.open.get().to_string()
            on:click=move |_| {
                if controller.context_ready() { drawer.toggle(); }
            }>
            <span>{labels.get_value().cart}</span>
            <span aria-label=move || controller.confirmed_item_count().is_none().then(|| labels.get_value().unknown)>
                {move || buyer_cart_badge(controller.confirmed_item_count())}
            </span>
        </button>
    }
}

#[component]
fn CartContents(
    controller: BuyerCartController,
    locale: StoredValue<Option<String>>,
    labels: StoredValue<Labels>,
    on_open_change: Callback<bool>,
    checkout_route: StoredValue<Option<String>>,
) -> impl IntoView {
    let base = StoredValue::new(
        use_context::<UiRouteContext>()
            .unwrap_or_else(|| UiRouteContext {
                locale: locale.get_value(),
                ..Default::default()
            })
            .module_route_base("cart"),
    );
    let close = move |_| on_open_change.run(false);
    view! {
        <div class="flex min-h-0 flex-1 flex-col" aria-busy=move || controller.busy.get().to_string()>
            <div class="min-h-0 flex-1 space-y-4 overflow-y-auto overscroll-contain p-4 sm:p-6">
                {move || controller.session.get().notice(locale.get_value().as_deref())
                    .map(|notice| view! { <p role="status" class="rounded-lg border border-border p-3 text-sm text-muted-foreground">{notice}</p> })}
                {move || {
                    if controller.busy.get() {
                        return view! {
                            <p role="status" class="grid min-h-40 place-content-center text-sm text-muted-foreground">{labels.get_value().pending}</p>
                        }.into_any();
                    }
                    let session = controller.session.get();
                    let confirmed = controller.confirmed_item_count().is_some();
                    if session.phase == BuyerCartPhase::Empty || (confirmed &&
                        session.cart.as_ref().is_some_and(|cart| cart.line_items.is_empty())) {
                        let labels = labels.get_value();
                        let title = if confirmed { labels.empty } else { labels.no_reference };
                        return view! {
                            <div class="grid min-h-56 place-content-center justify-items-center gap-3 text-center">
                                <h3 class="font-semibold">{title}</h3>
                                <p class="max-w-64 text-sm text-muted-foreground">{labels.empty_subtitle}</p>
                                <button type="button" on:click=close
                                    class="min-h-10 rounded-lg border border-border px-4 text-sm font-semibold hover:bg-accent">
                                    {labels.continue_shopping}
                                </button>
                            </div>
                        }.into_any();
                    }
                    if !confirmed {
                        return if session.notice(locale.get_value().as_deref()).is_none() {
                            view! { <p role="status" class="text-sm text-muted-foreground">{labels.get_value().unknown}</p> }.into_any()
                        } else {
                            ().into_any()
                        };
                    }
                    session.cart.map(|cart| {
                        let lines = cart.line_items.into_iter().map(|item| {
                            let decrement_id = item.id.clone();
                            let remove_id = item.id;
                            let single = item.quantity <= 1;
                            let decrease = format!("{}: {}", labels.get_value().decrease, item.title);
                            let remove = format!("{}: {}", labels.get_value().remove, item.title);
                            let unit_price = labels.get_value().unit_price;
                            view! {
                                <li class="rounded-xl border border-border bg-background p-3">
                                    <div class="flex items-start justify-between gap-2">
                                        <div class="min-w-0">
                                            <h3 class="break-words text-sm font-semibold">{item.title}</h3>
                                            {item.sku.map(|sku| view! { <p class="break-all text-xs text-muted-foreground">"SKU: "{sku}</p> })}
                                            <p class="text-xs text-muted-foreground">{unit_price}": "{item.unit_price}" "{item.currency_code.clone()}</p>
                                        </div>
                                        <button type="button" class="inline-flex size-10 shrink-0 items-center justify-center rounded-lg text-muted-foreground hover:bg-accent hover:text-destructive focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-50"
                                            disabled=move || !controller.can_write() aria-label=remove
                                            on:click=move |_| {
                                                let id = remove_id.clone();
                                                spawn_local(async move { controller.change_line(id, BuyerCartLineAction::Remove, locale.get_value()).await; });
                                            }><span aria-hidden="true">"×"</span></button>
                                    </div>
                                    <div class="mt-2 flex flex-wrap items-center justify-between gap-2">
                                        <div class="inline-flex items-center rounded-lg border border-border">
                                            <button type="button" class="inline-flex size-10 shrink-0 items-center justify-center rounded-lg text-muted-foreground hover:bg-accent hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-50"
                                                disabled=move || single || !controller.can_write() aria-label=decrease
                                                on:click=move |_| {
                                                    let id = decrement_id.clone();
                                                    spawn_local(async move { controller.change_line(id, BuyerCartLineAction::Decrement, locale.get_value()).await; });
                                                }><span aria-hidden="true">"−"</span></button>
                                            <span class="min-w-7 px-2 text-center text-sm font-semibold tabular-nums">{item.quantity.to_string()}</span>
                                        </div>
                                        <span class="break-all text-sm font-semibold tabular-nums">{item.total_price}" "{item.currency_code}</span>
                                    </div>
                                </li>
                            }
                        }).collect_view();
                        view! { <ul class="space-y-3">{lines}</ul> }
                    }).into_any()
                }}
                {move || controller.session.get().can_inspect().then(|| view! {
                    <button type="button" class="rounded-lg border border-border px-3 py-2 text-sm disabled:opacity-50"
                        disabled=move || !controller.can_reset() on:click=move |_| controller.inspect()>{labels.get_value().inspect}</button>
                })}
                {move || matches!(controller.session.get().phase, BuyerCartPhase::RestoreFailed | BuyerCartPhase::Unconfirmed).then(|| view! {
                    <button type="button" class="rounded-lg border border-border px-3 py-2 text-sm disabled:opacity-50"
                        disabled=move || !controller.can_reset() on:click=move |_| controller.reset_reference()>{labels.get_value().reset}</button>
                })}
            </div>
            {move || controller.confirmed_item_count().is_some_and(|count| count > 0)
                .then(|| controller.session.get().cart).flatten().map(|cart| {
                    let checkout_link = checkout_route.with_value(|route| {
                        route.as_deref().and_then(|base| checkout_href(base, &cart))
                    });
                    let view_cart_class = if checkout_link.is_some() {
                        "flex min-h-10 items-center justify-center rounded-lg border border-border px-4 text-sm font-medium hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring"
                    } else {
                        "flex min-h-11 items-center justify-center rounded-lg bg-primary px-4 text-sm font-semibold text-primary-foreground hover:bg-primary/90 focus-visible:outline-2 focus-visible:outline-ring"
                    };
                    let href = format!("{}?{}", base.get_value(), encode_ui_query_pairs(&[("cart_id", cart.id.as_str())]));
                    let labels = labels.get_value();
                    let has_discount = cart.adjustment_total.bytes().any(|byte| matches!(byte, b'1'..=b'9'));
                    let has_shipping = cart.shipping_total.bytes().any(|byte| matches!(byte, b'1'..=b'9'));
                    let shipping_selected = !cart.delivery_groups.is_empty()
                        && cart.delivery_groups.iter().all(|group| group.selected_shipping_option_id.is_some());
                    let currency = cart.currency_code;
                    let shipping = if has_shipping || shipping_selected {
                        format!("{} {currency}", cart.shipping_total)
                    } else {
                        labels.shipping_calculated
                    };
                    view! {
                        <footer class="shrink-0 space-y-3 border-t border-border bg-card px-4 py-4 sm:px-6">
                            <dl class="space-y-2 text-sm tabular-nums">
                                <div class="flex justify-between gap-3">
                                    <dt>{labels.subtotal}</dt>
                                    <dd class="break-all text-end">{format!("{} {currency}", cart.subtotal_amount)}</dd>
                                </div>
                                {has_discount.then(|| view! {
                                    <div class="flex justify-between gap-3 text-destructive">
                                        <dt>{labels.discount}</dt>
                                        <dd class="break-all text-end">{format!("−{} {currency}", cart.adjustment_total)}</dd>
                                    </div>
                                })}
                                <div class="flex justify-between gap-3 text-muted-foreground">
                                    <dt>{labels.shipping}</dt><dd class="text-end">{shipping}</dd>
                                </div>
                                <div class="flex justify-between gap-3 border-t border-border pt-2 font-semibold">
                                    <dt>{labels.total}</dt>
                                    <dd class="break-all text-end">{format!("{} {currency}", cart.total_amount)}</dd>
                                </div>
                            </dl>
                            {checkout_link.map(|href| view! {
                                <a class="flex min-h-11 items-center justify-center rounded-lg bg-primary px-4 text-sm font-semibold text-primary-foreground hover:bg-primary/90 focus-visible:outline-2 focus-visible:outline-ring" href=href>
                                    {labels.checkout}
                                </a>
                            })}
                            <a class=view_cart_class href=href>
                                {labels.view_cart}
                            </a>
                            <button type="button" class="min-h-9 w-full rounded-lg text-sm text-muted-foreground hover:bg-accent" on:click=close>
                                {labels.continue_shopping}
                            </button>
                        </footer>
                    }
                })}
        </div>
    }
}
