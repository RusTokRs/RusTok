use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_ui_routing::read_route_query_value;
use rustok_fulfillment_storefront::core::{
    SelectShippingOptionRequest as FulfillmentSelectShippingOptionRequest,
    confirmed_shipping_option, delivery_groups_addressable,
};
use rustok_fulfillment_storefront::{
    FulfillmentDeliveryCountry, FulfillmentShippingSelectionPanel,
};
use rustok_order_storefront::checkout_details::CheckoutDetailsDraft;
use rustok_order_storefront::transport::CompleteCheckoutRequest;
use rustok_order_storefront::{
    OrderCheckoutCompleteButton, OrderCheckoutDetailsFields, OrderCheckoutReceipt,
};
use rustok_payment_storefront::transport::PaymentCollectionCreateRequest;
use rustok_payment_storefront::{
    PaymentCheckoutReceiptStatus, PaymentCheckoutStatusCard, PaymentCollectionActionButton,
};
use rustok_ui_core::{UiEnabledModules, UiRouteContext};

use crate::i18n::t;
use crate::model::{
    StorefrontCheckoutCompletion, StorefrontCheckoutWorkspace, StorefrontCommerceData,
};
use crate::{core, transport};

/// The section index, not the Product catalog or Commerce checkout.
#[component]
pub fn ShopHome(
    locale: String,
    catalog_href: String,
    #[prop(optional_no_strip)] catalog_tools: Option<AnyView>,
    #[prop(optional_no_strip)] decoration: Option<AnyView>,
) -> impl IntoView {
    use rustok_ui::{ButtonVariant, Size, button_classes};
    view! {
        <section class="mx-auto max-w-5xl space-y-6 px-4 py-8">
            <div class="flex flex-wrap items-center justify-between gap-3">
                <h1 class="text-4xl font-bold text-foreground">{shop_home_title(&locale)}</h1>
                <a href=catalog_href class=button_classes(ButtonVariant::Outline, Size::Lg, None)>
                    {t(Some(&locale), "commerce-shop-open-catalog", "Browse the catalog")}
                </a>
            </div>
            {catalog_tools}
            {decoration}
        </section>
    }
}

pub fn shop_home_title(locale: &str) -> String {
    t(Some(locale), "commerce-shop-title", "Shop")
}

#[component]
pub fn CommerceView() -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let selected_locale = route_context.locale.clone();
    let payment_enabled =
        use_context::<UiEnabledModules>().is_some_and(|modules| modules.0.contains("payment"));
    let selected_locale_for_checkout = selected_locale.clone();
    let route_state = core::build_storefront_route_state(read_route_query_value(
        &route_context,
        core::SELECTED_CART_QUERY_KEY,
    ));
    let selected_cart_id = route_state.selected_cart_id.clone();
    let shell_view = core::build_storefront_shell_view_model(selected_locale.as_deref());
    let badge = shell_view.badge;
    let title = shell_view.title;
    let subtitle = shell_view.subtitle;
    let load_error = shell_view.load_error;
    let action_error_label = shell_view.action_error;

    let (refresh_nonce, set_refresh_nonce) = signal(0_u64);
    let (action_busy, set_action_busy) = signal(false);
    let (action_error, set_action_error) = signal(Option::<String>::None);
    let (completion, set_completion) = signal(Option::<StorefrontCheckoutCompletion>::None);
    // The Order button can remount when Commerce refreshes its read-side workspace.
    // Keep the submitted Order request, including its key, at the route owner.
    let checkout_attempt = RwSignal::new(None::<CompleteCheckoutRequest>);
    let checkout_draft = RwSignal::new(CheckoutDetailsDraft::default());
    let checkout_retry = Signal::derive(move || checkout_attempt.get().is_some());

    let resource_locale = selected_locale.clone();
    let resource = Resource::new_blocking(
        move || {
            (
                selected_cart_id.clone(),
                resource_locale.clone(),
                refresh_nonce.get(),
            )
        },
        move |(cart_id, locale, _)| async move {
            transport::fetch_storefront_commerce(core::build_fetch_commerce_request(
                cart_id, locale,
            ))
            .await
        },
    );

    let on_create_payment_collection = {
        let action_error_label = action_error_label.clone();
        Callback::new(move |request: PaymentCollectionCreateRequest| {
            if !payment_enabled
                || action_busy.get_untracked()
                || checkout_attempt.get_untracked().is_some()
            {
                return;
            }
            let action_error_label = action_error_label.clone();
            set_action_busy.set(true);
            set_action_error.set(None);
            set_completion.set(None);
            spawn_local(async move {
                match transport::create_storefront_payment_collection(request).await {
                    Ok(_) => set_refresh_nonce.update(|value| *value += 1),
                    Err(err) => set_action_error.set(Some(core::error_with_context(
                        action_error_label.as_str(),
                        &err.to_string(),
                    ))),
                }
                set_action_busy.set(false);
            });
        })
    };

    let on_select_shipping_option = {
        let action_error_label = action_error_label.clone();
        Callback::new(
            move |(cart, request): (
                crate::model::StorefrontCheckoutCart,
                FulfillmentSelectShippingOptionRequest,
            )| {
                if action_busy.get_untracked() || checkout_attempt.get_untracked().is_some() {
                    return;
                }
                let action_error_label = action_error_label.clone();
                set_action_busy.set(true);
                set_action_error.set(None);
                set_completion.set(None);
                spawn_local(async move {
                    match transport::select_storefront_shipping_option(
                        core::build_select_shipping_option_request(
                            cart,
                            request.shipping_profile_slug,
                            request.seller_id,
                            request.shipping_option_id,
                        ),
                    )
                    .await
                    {
                        Ok(()) => set_refresh_nonce.update(|value| *value += 1),
                        Err(err) => set_action_error.set(Some(core::error_with_context(
                            action_error_label.as_str(),
                            &err.to_string(),
                        ))),
                    }
                    set_action_busy.set(false);
                });
            },
        )
    };

    let on_change_delivery_country = {
        let unconfirmed = t(
            selected_locale.as_deref(),
            "commerce-checkout-deliveryCountryUnconfirmed",
            "The new delivery country has not been confirmed. Check the updated cart before trying again.",
        );
        let pending_order = t(
            selected_locale.as_deref(),
            "commerce-checkout-unconfirmed",
            "The order result is unconfirmed. Check your orders or retry this same checkout.",
        );
        Callback::new(
            move |(cart_id, country, tenant): (String, String, Option<String>)| {
                if action_busy.get_untracked() || completion.get_untracked().is_some() {
                    return;
                }
                if checkout_attempt.get_untracked().is_some() {
                    set_action_error.set(Some(pending_order.clone()));
                    return;
                }
                let unconfirmed = unconfirmed.clone();
                set_action_busy.set(true);
                set_action_error.set(None);
                spawn_local(async move {
                    let result = rustok_fulfillment_storefront::transport::change_delivery_country(
                        cart_id, country, tenant,
                    )
                    .await;
                    if result.is_err() {
                        set_action_error.set(Some(unconfirmed));
                    }
                    // Read the persisted country, totals and applicable rates; do not paint a
                    // successful client selection or retry a command based on its local input.
                    set_refresh_nonce.update(|value| *value += 1);
                    set_action_busy.set(false);
                });
            },
        )
    };

    let on_complete_checkout = {
        let unconfirmed = t(
            selected_locale_for_checkout.as_deref(),
            "commerce-checkout-unconfirmed",
            "The order result is unconfirmed. Check your orders or retry this same checkout.",
        );
        Callback::new(move |request: CompleteCheckoutRequest| {
            if action_busy.get_untracked() || completion.get_untracked().is_some() {
                return;
            }
            let request = match checkout_attempt.get_untracked() {
                Some(previous) if previous.cart_id == request.cart_id => previous,
                Some(_) => return,
                None if request.details.is_some() => {
                    checkout_attempt.set(Some(request.clone()));
                    request
                }
                None => return,
            };
            let unconfirmed = unconfirmed.clone();
            set_action_busy.set(true);
            set_action_error.set(None);
            spawn_local(async move {
                match transport::complete_storefront_checkout(request).await {
                    Ok(result) if !result.order_id.trim().is_empty() => {
                        set_completion.set(Some(result));
                    }
                    Ok(_) | Err(_) => set_action_error.set(Some(unconfirmed)),
                }
                set_action_busy.set(false);
            });
        })
    };

    view! {
        <section class="rounded-[2rem] border border-border bg-card p-8 shadow-sm">
            <div class="max-w-3xl space-y-3">
                <span class="inline-flex items-center rounded-full border border-border px-3 py-1 text-xs font-medium uppercase tracking-[0.2em] text-muted-foreground">{badge}</span>
                <h2 class="text-3xl font-semibold text-card-foreground">{title}</h2>
                <p class="text-sm text-muted-foreground">{subtitle}</p>
            </div>
            <div class="mt-6 space-y-4">
                {move || {
                    action_error.get().map(|error| {
                        view! {
                            <div class="rounded-2xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">
                                {error}
                            </div>
                        }
                    })
                }}
                {move || {
                    if let Some(result) = completion.get() {
                        return view! {
                            <div class="mx-auto max-w-3xl space-y-4">
                                <OrderCheckoutReceipt
                                    order_id=result.order_id
                                    order_status=result.order_status
                                    total_amount=result.total_amount
                                    currency_code=result.currency_code
                                />
                                {payment_enabled.then(|| view! {
                                    <PaymentCheckoutReceiptStatus status=result.payment_collection_status />
                                })}
                            </div>
                        }.into_any();
                    }
                    let load_error = load_error.clone();
                    view! {
                        <Suspense fallback=|| view! { <div class="space-y-4"><div class="h-48 animate-pulse rounded-3xl bg-muted"></div><div class="grid gap-3 md:grid-cols-2"><div class="h-48 animate-pulse rounded-2xl bg-muted"></div><div class="h-48 animate-pulse rounded-2xl bg-muted"></div></div></div> }>
                            {move || {
                                let resource = resource;
                                let load_error = load_error.clone();
                                let on_create_payment_collection = on_create_payment_collection;
                                let on_complete_checkout = on_complete_checkout;
                                Suspend::new(async move {
                                    match resource.await {
                                        Ok(data) => view! {
                                            <CommerceShowcase
                                                data
                                                busy=action_busy
                                                checkout_draft
                                                checkout_retry
                                                on_create_payment_collection
                                                on_select_shipping_option
                                                on_change_delivery_country
                                                on_complete_checkout
                                            />
                                        }.into_any(),
                                        Err(err) => view! { <div class="rounded-2xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">{format!("{}: {err}", load_error)}</div> }.into_any(),
                                    }
                                })
                            }}
                        </Suspense>
                    }.into_any()
                }}
            </div>
        </section>
    }
}

#[component]
fn CommerceShowcase(
    data: StorefrontCommerceData,
    busy: ReadSignal<bool>,
    checkout_draft: RwSignal<CheckoutDetailsDraft>,
    checkout_retry: Signal<bool>,
    on_create_payment_collection: Callback<PaymentCollectionCreateRequest>,
    on_select_shipping_option: Callback<(
        crate::model::StorefrontCheckoutCart,
        FulfillmentSelectShippingOptionRequest,
    )>,
    on_change_delivery_country: Callback<(String, String, Option<String>)>,
    on_complete_checkout: Callback<CompleteCheckoutRequest>,
) -> impl IntoView {
    view! {
        <div class="grid gap-6 xl:grid-cols-[minmax(0,0.9fr)_minmax(0,1.1fr)]">
            <ContextCard data=data.clone() />
            <div class="space-y-6">
                <CheckoutWorkspace
                    selected_cart_id=data.selected_cart_id
                    tenant_slug=data.tenant_slug
                    checkout=data.checkout
                    busy
                    checkout_draft
                    checkout_retry
                    on_create_payment_collection
                    on_select_shipping_option
                    on_change_delivery_country
                    on_complete_checkout
                />
                <SurfaceRail />
            </div>
        </div>
    }
}

#[component]
fn ContextCard(data: StorefrontCommerceData) -> impl IntoView {
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let context_view = core::build_storefront_context_view_model(data, locale.as_deref());

    view! {
        <article class="rounded-3xl border border-border bg-background p-8">
            <div class="space-y-3">
                <span class="inline-flex items-center rounded-full border border-border px-3 py-1 text-xs font-medium uppercase tracking-[0.18em] text-muted-foreground">
                    {t(locale.as_deref(), "commerce.context.badge", "storefront context")}
                </span>
                <h3 class="text-2xl font-semibold text-card-foreground">
                    {t(locale.as_deref(), "commerce.context.title", "Active storefront context")}
                </h3>
                <p class="text-sm leading-7 text-muted-foreground">
                    {t(locale.as_deref(), "commerce.context.subtitle", "This aggregate route now exposes the request context that still coordinates checkout, payment collection, and delivery orchestration across split modules.")}
                </p>
            </div>
            <div class="mt-6 grid gap-3 md:grid-cols-2">
                <MetricCard title=t(locale.as_deref(), "commerce.context.locale", "Effective locale") value=context_view.effective_locale />
                <MetricCard title=t(locale.as_deref(), "commerce.context.tenant", "Tenant") value=context_view.tenant />
                <MetricCard title=t(locale.as_deref(), "commerce.context.tenantDefault", "Tenant default locale") value=context_view.tenant_default_locale />
                <MetricCard title=t(locale.as_deref(), "commerce.context.channel", "Channel") value=context_view.channel />
            </div>
            <div class="mt-3">
                <MetricCard title=t(locale.as_deref(), "commerce.context.resolution", "Channel source") value=context_view.channel_resolution_source />
            </div>
        </article>
    }
}

#[component]
fn CheckoutWorkspace(
    selected_cart_id: Option<String>,
    tenant_slug: Option<String>,
    checkout: Option<StorefrontCheckoutWorkspace>,
    busy: ReadSignal<bool>,
    checkout_draft: RwSignal<CheckoutDetailsDraft>,
    checkout_retry: Signal<bool>,
    on_create_payment_collection: Callback<PaymentCollectionCreateRequest>,
    on_select_shipping_option: Callback<(
        crate::model::StorefrontCheckoutCart,
        FulfillmentSelectShippingOptionRequest,
    )>,
    on_change_delivery_country: Callback<(String, String, Option<String>)>,
    on_complete_checkout: Callback<CompleteCheckoutRequest>,
) -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale = route_context.locale.clone();
    let cart_base_href = route_context.module_route_base("cart");
    let payment_enabled =
        use_context::<UiEnabledModules>().is_some_and(|modules| modules.0.contains("payment"));

    match selected_cart_id {
        None => view! {
            <article class="rounded-3xl border border-dashed border-border p-8">
                <h3 class="text-lg font-semibold text-card-foreground">
                    {t(locale.as_deref(), "commerce.checkout.empty.title", "No checkout cart selected")}
                </h3>
                <p class="mt-2 text-sm text-muted-foreground">
                    {t(locale.as_deref(), "commerce.checkout.empty.body", "Open this route with `?cart_id=` to load aggregate checkout state for a storefront cart. Discovery and line-item edits already live in module-owned packages.")}
                </p>
                <div class="mt-4">
                    <a class="inline-flex text-sm font-medium text-primary hover:underline" href=cart_base_href>
                        {t(locale.as_deref(), "commerce.checkout.empty.openCart", "Open cart module")}
                    </a>
                </div>
            </article>
        }.into_any(),
        Some(cart_id) => {
            let cart_href = format!("{cart_base_href}?cart_id={cart_id}");
            match checkout.and_then(|workspace| workspace.cart.map(|cart| (cart, workspace.payment_collection))) {
                Some((cart, payment_collection)) => {
                    let delivery_groups = core::build_fulfillment_delivery_groups(cart.delivery_groups.clone());
                    let delivery_ready = delivery_groups_addressable(&delivery_groups)
                        && delivery_groups.iter().all(|group| confirmed_shipping_option(group).is_some());
                    let checkout_ready = cart.status == "active" && cart.line_item_count > 0 && delivery_ready;
                    let requires_shipping = !delivery_groups.is_empty();
                    let country = cart.country_code.clone();
                    let checkout_details = Signal::derive(move || {
                        checkout_draft.with(|draft| draft.prepare(country.as_deref(), requires_shipping))
                    });
                    let checkout_locked = Signal::derive(move || busy.get() || checkout_retry.get());
                    let shipping = if delivery_ready {
                        format!("{} {}", cart.shipping_total, cart.currency_code)
                    } else {
                        "—".to_string()
                    };
                    let has_discount = cart.adjustment_total.bytes().any(|byte| matches!(byte, b'1'..=b'9'));
                    let payable = if delivery_ready {
                        format!("{} {}", cart.total_amount, cart.currency_code)
                    } else {
                        "—".to_string()
                    };
                    view! {
                    <article class="rounded-3xl border border-border bg-background p-8">
                        <div class="space-y-3">
                            <span class="inline-flex items-center rounded-full border border-border px-3 py-1 text-xs font-medium uppercase tracking-[0.18em] text-muted-foreground">
                                {t(locale.as_deref(), "commerce.checkout.badge", "checkout workspace")}
                            </span>
                            <h3 class="text-2xl font-semibold text-card-foreground">
                                {t(locale.as_deref(), "commerce.checkout.title", "Aggregate checkout orchestration")}
                            </h3>
                            <p class="text-sm leading-7 text-muted-foreground">
                                {t(locale.as_deref(), "commerce.checkout.subtitle", "This workspace keeps only the aggregate steps that still span cart, payment, order, and fulfillment boundaries.")}
                            </p>
                        </div>
                        {(cart.status == "active" && cart.line_item_count > 0).then(|| view! {
                            <FulfillmentDeliveryCountry
                                current_country=cart.country_code.clone()
                                busy
                                on_change_country={
                                    let id = cart.id.clone();
                                    let tenant = tenant_slug.clone();
                                    Callback::new(move |country| {
                                        on_change_delivery_country.run((id.clone(), country, tenant.clone()))
                                    })
                                }
                            />
                        })}
                        <FulfillmentShippingSelectionPanel
                            delivery_groups
                            labels=core::build_fulfillment_shipping_selection_labels(locale.as_deref())
                            busy
                            on_select_shipping_option={
                                let cart = cart.clone();
                                Callback::new(move |request| on_select_shipping_option.run((cart.clone(), request)))
                            }
                        />
                        {(cart.status == "active" && cart.line_item_count > 0).then(|| view! {
                            <OrderCheckoutDetailsFields draft=checkout_draft requires_shipping disabled=checkout_locked />
                        })}
                        <dl class="mt-6 space-y-2 rounded-xl border border-border bg-card p-4 text-sm tabular-nums">
                            <div class="flex justify-between gap-3">
                                <dt>{t(locale.as_deref(), "commerce-checkout-ownerSubtotal", "Subtotal")}</dt>
                                <dd>{format!("{} {}", cart.subtotal_amount, cart.currency_code)}</dd>
                            </div>
                            {has_discount.then(|| view! {
                                <div class="flex justify-between gap-3">
                                    <dt>{t(locale.as_deref(), "commerce-checkout-ownerDiscount", "Discount")}</dt>
                                    <dd>{format!("−{} {}", cart.adjustment_total, cart.currency_code)}</dd>
                                </div>
                            })}
                            <div class="flex justify-between gap-3">
                                <dt>{t(locale.as_deref(), "commerce-checkout-ownerShipping", "Shipping")}</dt>
                                <dd>{shipping}</dd>
                            </div>
                            <div class="flex justify-between gap-3 border-t border-border pt-2 font-semibold">
                                <dt>{t(locale.as_deref(), "commerce-checkout-ownerTotal", "Total")}</dt>
                                <dd>{payable}</dd>
                            </div>
                        </dl>
                        {(!delivery_ready).then(|| view! {
                            <p role="status" class="mt-3 text-sm text-muted-foreground">
                                {t(locale.as_deref(), "commerce-checkout-ownerDeliveryRequired", "Choose a confirmed shipping method for each delivery group.")}
                            </p>
                        })}
                        <div class="mt-6 grid gap-3 md:grid-cols-2">
                            <a class="inline-flex items-center justify-center rounded-full border border-border px-4 py-2 text-sm font-medium text-card-foreground transition hover:bg-muted" href=cart_href>
                                {t(locale.as_deref(), "commerce.checkout.openCart", "Open cart workspace")}
                            </a>
                            {checkout_ready.then(|| view! {
                                {payment_enabled.then(|| view! {
                                    <PaymentCollectionActionButton
                                        cart_id=cart.id.clone()
                                        busy
                                        labels=core::build_payment_collection_action_labels(locale.as_deref())
                                        on_create_payment_collection
                                    />
                                })}
                                <OrderCheckoutCompleteButton
                                    cart_id=cart.id.clone()
                                    busy
                                    labels=core::build_order_checkout_action_labels(locale.as_deref())
                                    details=checkout_details
                                    retry=checkout_retry
                                    on_complete_checkout
                                />
                            })}
                        </div>
                        {payment_enabled.then(|| view! {
                            <div class="mt-6">
                                <PaymentCheckoutStatusCard
                                    status=core::checkout_payment_status(payment_collection)
                                    explain=true
                                />
                            </div>
                        })}
                    </article>
                }.into_any()
                },
                None => view! {
                    <article class="rounded-3xl border border-dashed border-border p-8">
                        <h3 class="text-lg font-semibold text-card-foreground">
                            {t(locale.as_deref(), "commerce.checkout.missing.title", "Checkout cart not found")}
                        </h3>
                        <p class="mt-2 text-sm text-muted-foreground">
                            {t(locale.as_deref(), "commerce.checkout.missing.body", "The requested cart could not be resolved for aggregate checkout state in this tenant.")}
                        </p>
                        <div class="mt-4 text-xs font-medium uppercase tracking-[0.18em] text-muted-foreground">{cart_id}</div>
                    </article>
                }.into_any(),
            }
        }
    }
}

#[component]
fn SurfaceRail() -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale = route_context.locale.clone();
    let region_href = route_context.module_route_base("regions");
    let product_href = route_context.module_route_base("products");
    let pricing_href = route_context.module_route_base("pricing");
    let cart_href = route_context.module_route_base("cart");

    view! {
        <div class="space-y-4">
            <div class="space-y-2">
                <h3 class="text-lg font-semibold text-card-foreground">
                    {t(locale.as_deref(), "commerce.surface.title", "Module-owned storefront surfaces")}
                </h3>
                <p class="text-sm text-muted-foreground">
                    {t(locale.as_deref(), "commerce.surface.subtitle", "Discovery and cart editing now belong to split modules. Commerce stays here only where flows still cross cart, region, pricing, order, and fulfillment boundaries.")}
                </p>
            </div>
            <div class="grid gap-3">
                <SurfaceCard
                    badge=t(locale.as_deref(), "commerce.surface.region.badge", "region")
                    title=t(locale.as_deref(), "commerce.surface.region.title", "Regions")
                    body=t(locale.as_deref(), "commerce.surface.region.body", "Region discovery now lives in the region-owned storefront package and owns country/currency selection.")
                    href=Some(region_href)
                />
                <SurfaceCard
                    badge=t(locale.as_deref(), "commerce.surface.product.badge", "product")
                    title=t(locale.as_deref(), "commerce.surface.product.title", "Catalog")
                    body=t(locale.as_deref(), "commerce.surface.product.body", "Published catalog discovery and product detail now live in the product-owned storefront package.")
                    href=Some(product_href)
                />
                <SurfaceCard
                    badge=t(locale.as_deref(), "commerce.surface.pricing.badge", "pricing")
                    title=t(locale.as_deref(), "commerce.surface.pricing.title", "Pricing")
                    body=t(locale.as_deref(), "commerce.surface.pricing.body", "Public pricing atlas, currency coverage, and sale markers now live in the pricing-owned storefront package.")
                    href=Some(pricing_href)
                />
                <SurfaceCard
                    badge=t(locale.as_deref(), "commerce.surface.cart.badge", "cart")
                    title=t(locale.as_deref(), "commerce.surface.cart.title", "Cart")
                    body=t(locale.as_deref(), "commerce.surface.cart.body", "Cart inspection and safe line-item decrement/remove actions now live in the cart-owned storefront package.")
                    href=Some(cart_href)
                />
                <SurfaceCard
                    badge=t(locale.as_deref(), "commerce.surface.aggregate.badge", "aggregate")
                    title=t(locale.as_deref(), "commerce.surface.aggregate.title", "Remaining aggregate scope")
                    body=t(locale.as_deref(), "commerce.surface.aggregate.body", "Payment collection, checkout completion, and delivery orchestration remain in commerce because they still coordinate multiple split modules.")
                    href=None
                />
            </div>
        </div>
    }
}

#[component]
fn SurfaceCard(badge: String, title: String, body: String, href: Option<String>) -> impl IntoView {
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;

    view! {
        <article class="rounded-2xl border border-border bg-background p-5">
            <div class="text-xs font-medium uppercase tracking-[0.18em] text-muted-foreground">{badge}</div>
            <h4 class="mt-2 text-base font-semibold text-card-foreground">{title}</h4>
            <p class="mt-2 text-sm leading-7 text-muted-foreground">{body}</p>
            {match href {
                Some(href) => view! {
                    <div class="mt-4">
                        <a class="inline-flex text-sm font-medium text-primary hover:underline" href=href>
                            {t(locale.as_deref(), "commerce.surface.open", "Open")}
                        </a>
                    </div>
                }.into_any(),
                None => view! {
                    <div class="mt-4 text-xs font-medium uppercase tracking-[0.18em] text-muted-foreground">
                        {t(locale.as_deref(), "commerce.surface.here", "stays here")}
                    </div>
                }.into_any(),
            }}
        </article>
    }
}

#[component]
fn MetricCard(title: String, value: String) -> impl IntoView {
    view! { <article class="rounded-2xl border border-border bg-card p-4"><div class="text-xs font-medium uppercase tracking-[0.18em] text-muted-foreground">{title}</div><div class="mt-2 text-lg font-semibold text-card-foreground break-all">{value}</div></article> }
}
