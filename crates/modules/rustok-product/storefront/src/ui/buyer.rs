//! Framework bindings only: Product owns selection/quotes, Cart owns its buyer lifecycle.

use crate::core::buyer::{
    self, BuyerInput, BuyerQuoteCycle, BuyerQuoteObservation, ProductBuyerSnapshot, QuantityStep,
};
use leptos::prelude::*;
use rustok_ui::{BadgeVariant, ButtonVariant, SelectOption, Size, button_classes};
use rustok_ui_leptos::{Alert, Badge, Button, Input, Label, Select};

#[cfg(feature = "ssr")]
pub(super) async fn read_initial_quote(
    product: &crate::model::ProductDetail,
    route: &rustok_ui_core::UiRouteContext,
) -> Option<BuyerQuoteObservation> {
    let route_input = buyer::route_input(route).ok()?;
    let input = buyer::build_input(product, route, &route_input).ok()?;
    let request = buyer::quote_request(product, &input).ok()??;
    let result = crate::transport::fetch_buyer_quote(request.clone())
        .await
        .map_err(|error| error.to_string());
    Some(buyer::observe_quote(
        product,
        request,
        BuyerQuoteCycle::default(),
        result,
    ))
}

#[component]
pub(super) fn ProductBuyerIsland(
    snapshot: ProductBuyerSnapshot,
    initial_quote: Option<BuyerQuoteObservation>,
) -> impl IntoView {
    let locale = snapshot.route.locale.clone();
    let encoded = match buyer::encode_snapshot(&snapshot) {
        Ok(encoded) => encoded,
        Err(error) => {
            let input =
                buyer::build_input(&snapshot.product, &snapshot.route, &snapshot.input).ok();
            let availability = input
                .as_ref()
                .and_then(|input| buyer::selected_availability(&snapshot.product, input));
            let sku = input
                .as_ref()
                .and_then(|input| buyer::selected_sku(&snapshot.product, &input.values))
                .map(str::to_owned);
            let message = buyer::error_message(error, locale.as_deref());
            return view! {
                <ProductAvailability availability=Signal::derive(move || availability) locale=locale.clone() />
                <Alert>{message}</Alert>
                <ProductSku sku=Signal::derive(move || sku.clone()) locale />
            }.into_any();
        }
    };
    let tenant_slug = snapshot.tenant_slug.clone();
    view! {
        <div data-product-buyer-island="true" data-product-buyer-snapshot=encoded data-product-buyer-client-error-label=buyer::labels(locale.as_deref()).javascript>
            <rustok_auth_ui::ui::leptos::AuthProvider tenant_slug=tenant_slug.clone()><ProductBuyerInteraction snapshot initial_quote /></rustok_auth_ui::ui::leptos::AuthProvider>
        </div>
    }.into_any()
}

fn change_input(input: RwSignal<BuyerInput>, generation: RwSignal<u64>, next: BuyerInput) {
    // Invalidate synchronously, including A -> B -> A and same-key retries before any effect runs.
    generation.update(|value| *value = value.saturating_add(1));
    input.set(next);
}

#[component]
pub(super) fn ProductBuyerInteraction(
    snapshot: ProductBuyerSnapshot,
    #[prop(default = None)] initial_quote: Option<BuyerQuoteObservation>,
) -> impl IntoView {
    let initial = match buyer::build_input(&snapshot.product, &snapshot.route, &snapshot.input) {
        Ok(input) => input,
        Err(error) => return view! { <Alert>{buyer::error_message(error, snapshot.route.locale.as_deref())}</Alert> }.into_any(),
    };
    let refresh_recommendations = use_context::<Callback<Option<String>>>();
    let labels = StoredValue::new(buyer::labels(snapshot.route.locale.as_deref()));
    let base = snapshot
        .route
        .module_route_base(&crate::core::resolve_route_segment(
            snapshot.route.route_segment.as_deref(),
        ));
    let base = StoredValue::new(base);
    let snapshot = StoredValue::new(snapshot);
    let input = RwSignal::new(initial);
    let selected_axes = Memo::new(move |_| input.with(|input| input.values.clone()));
    let sku = Signal::derive(move || {
        snapshot.with_value(|snapshot| {
            selected_axes
                .with(|values| buyer::selected_sku(&snapshot.product, values).map(str::to_owned))
        })
    });
    let buyer_axes = Memo::new(move |_| {
        snapshot.with_value(|snapshot| buyer::axis_views(&snapshot.product, &selected_axes.get()))
    });
    let availability = Memo::new(move |_| {
        snapshot.with_value(|snapshot| {
            input.with(|input| buyer::selected_availability(&snapshot.product, input))
        })
    });
    let availability_locale = snapshot.with_value(|snapshot| snapshot.route.locale.clone());
    let buyer_section = NodeRef::<leptos::html::Section>::new();
    #[cfg(target_arch = "wasm32")]
    {
        let selection = Memo::new(move |_| {
            snapshot.with_value(|snapshot| {
                input.with(|input| {
                    buyer::selected_variant(&snapshot.product, &input.values)
                        .map(|variant| variant.id.clone())
                })
            })
        });
        // SSR already chose the initial photo. Subsequent SKU changes leave the
        // gallery's native thumbnail navigation independent of buyer quote changes.
        Effect::new(move |previous: Option<Option<String>>| {
            let selected = selection.get();
            if previous
                .as_ref()
                .is_some_and(|previous| previous != &selected)
            {
                snapshot.with_value(|snapshot| {
                    let variant = snapshot
                        .product
                        .variants
                        .iter()
                        .find(|variant| Some(&variant.id) == selected.as_ref());
                    let index = crate::core::variant_gallery_index(&snapshot.product, variant);
                    let id = crate::core::gallery_radio_id(&snapshot.product.id, index);
                    use web_sys::wasm_bindgen::JsCast;
                    if let Some(radio) = web_sys::window()
                        .and_then(|window| window.document())
                        .and_then(|document| document.get_element_by_id(&id))
                        .and_then(|element| element.dyn_into::<web_sys::HtmlElement>().ok())
                    {
                        radio.click();
                    } else if let Some(section) = buyer_section.get_untracked() {
                        // A single-photo gallery has no radio to emit the usual
                        // gallery change. Signal only the matching Product mount.
                        if let Ok(Some(article)) = section.closest("[data-product-detail-id]") {
                            if article.get_attribute("data-product-detail-id").as_deref()
                                == Some(snapshot.product.id.as_str())
                            {
                                if let Ok(Some(gallery)) =
                                    article.query_selector("[data-product-gallery]")
                                {
                                    let _ = gallery.set_attribute(
                                        "data-product-gallery-sku",
                                        selected.as_deref().unwrap_or(""),
                                    );
                                }
                            }
                        }
                    }
                });
            }
            selected
        });
    }
    let sync_share_link = Callback::new(move |()| {
        #[cfg(target_arch = "wasm32")]
        {
            let Some(section) = buyer_section.get_untracked() else {
                return;
            };
            let Ok(Some(article)) = section.closest("[data-product-detail-id]") else {
                return;
            };
            snapshot.with_value(|snapshot| {
                if article.get_attribute("data-product-detail-id").as_deref()
                    != Some(snapshot.product.id.as_str())
                {
                    return;
                }
                let Ok(Some(root)) = article.query_selector("[data-product-share]") else {
                    return;
                };
                input.with_untracked(|input| {
                    let variant = buyer::share_variant_id(&snapshot.product, &input.values);
                    let Some(href) = buyer::public_product_share_href(
                        &base.get_value(),
                        &snapshot.product.id,
                        variant,
                    ) else {
                        return;
                    };
                    if root.get_attribute("data-product-share-href").as_deref()
                        == Some(href.as_str())
                    {
                        return;
                    }
                    let generation = root
                        .get_attribute("data-product-share-generation")
                        .and_then(|value| value.parse::<u64>().ok())
                        .unwrap_or_default()
                        .saturating_add(1);
                    let _ = root
                        .set_attribute("data-product-share-generation", &generation.to_string());
                    let _ = root.set_attribute("data-product-share-href", &href);
                    if let Ok(Some(link)) = root.query_selector("[data-product-share-direct]") {
                        let _ = link.set_attribute("href", &href);
                    }
                });
            });
        }
    });
    let generation = RwSignal::new(0_u64);
    let link_error = RwSignal::new(false);
    let saved_href = RwSignal::new(None::<(BuyerQuoteCycle, String, String)>);
    let interactive = RwSignal::new(cfg!(target_arch = "wasm32"));
    // A detached or server-rendered buyer has no host capability and stays read-only.
    // The mounted host injects the same Cart controller used by its drawer and landing bridge.
    let cart = use_context::<rustok_cart_storefront::BuyerCartController>().unwrap_or_else(|| {
        rustok_cart_storefront::use_buyer_cart(
            snapshot.with_value(|snapshot| snapshot.route.query.get("cart_id").cloned()),
            snapshot.with_value(|snapshot| snapshot.input.locale.clone()),
            snapshot.with_value(|snapshot| snapshot.tenant_slug.clone()),
            rustok_cart_storefront::CartCapability::new(false),
            Callback::new(|_| false),
            Callback::new(|_| None),
        )
    });
    // Read the current owner generations at every admission/settlement,
    // rather than trusting a cached cycle between reactive evaluations.
    let cycle = Signal::derive(move || BuyerQuoteCycle {
        input: generation.get(),
        scope: cart.generation(),
        capability: cart.capability_generation(),
        auth: cart.auth_generation(),
    });
    let quote = Resource::new(
        move || {
            (
                if cfg!(target_arch = "wasm32")
                    && generation.get() < u64::MAX
                    && cart.quote_context_ready()
                {
                    snapshot.with_value(|snapshot| {
                        buyer::quote_request(&snapshot.product, &input.get())
                    })
                } else {
                    Ok(None)
                },
                cycle.get(),
            )
        },
        move |(request, quote_cycle)| async move {
            match request {
                Ok(Some(request)) => {
                    // A resource fetch can be polled after its input or shared host changes.
                    // Do not transmit or publish a quote for an earlier buyer cycle.
                    if cfg!(target_arch = "wasm32")
                        && (cycle.try_get_untracked() != Some(quote_cycle)
                            || !cart.quote_context_ready_untracked())
                    {
                        return None;
                    }
                    let result = crate::transport::fetch_buyer_quote(request.clone())
                        .await
                        .map_err(|error| error.to_string());
                    if cfg!(target_arch = "wasm32")
                        && (cycle.try_get_untracked() != Some(quote_cycle)
                            || !cart.quote_context_ready_untracked())
                    {
                        return None;
                    }
                    snapshot.try_with_value(|snapshot| {
                        buyer::observe_quote(&snapshot.product, request, quote_cycle, result)
                    })
                }
                Ok(None) | Err(_) => None,
            }
        },
    );
    let initial_quote = StoredValue::new(initial_quote);
    let view_model = Signal::derive(move || {
        let observation = if cfg!(feature = "ssr") && !cfg!(target_arch = "wasm32") {
            initial_quote.get_value().map(|mut observation| {
                observation.cycle = cycle.get();
                observation
            })
        } else if cart.quote_context_ready() {
            quote.get().flatten()
        } else {
            None
        };
        snapshot.with_value(|snapshot| {
            buyer::build_view(
                &snapshot.product,
                &input.get(),
                cycle.get(),
                observation.as_ref(),
                snapshot.route.locale.as_deref(),
            )
        })
    });
    let href = Memo::new(move |_| {
        snapshot.with_value(|snapshot| {
            buyer::selection_with_cart_href(
                &base.get_value(),
                &snapshot.route,
                &snapshot.product,
                &input.get(),
                cart.reference(),
            )
        })
    });
    Effect::new(move |_| {
        let href = href.get();
        let selection_cycle = cycle.get();
        if interactive.get() && cart.quote_context_ready() {
            let saved = cart.persist_selection(href.clone());
            if cycle.try_get_untracked() != Some(selection_cycle)
                || !cart.quote_context_ready_untracked()
            {
                // A synchronous host callback can retire or dispose the
                // owner; do not publish its old URL or feedback.
                return;
            }
            let _disposed = link_error.try_set(saved.is_none());
            let _disposed = saved_href.try_set(saved.map(|actual| (selection_cycle, href, actual)));
        } else {
            let _disposed = link_error.try_set(false);
            let _disposed = saved_href.try_set(None);
        }
    });
    let locked = Signal::derive(move || !interactive.get() || cart.busy.try_get().unwrap_or(true));
    let quantity = Signal::derive(move || input.with(|input| input.quantity_text.clone()));
    let decrease_disabled = Signal::derive(move || {
        locked.get()
            || input.with(|input| {
                buyer::step_quantity(&input.quantity_text, QuantityStep::Decrease).is_none()
            })
    });
    let increase_disabled = Signal::derive(move || {
        locked.get()
            || input.with(|input| {
                buyer::step_quantity(&input.quantity_text, QuantityStep::Increase).is_none()
            })
    });
    let step_quantity = Callback::new(move |step: QuantityStep| {
        if locked.get_untracked() {
            return;
        }
        let current = input.get_untracked();
        if let Some(next) = buyer::step_quantity(&current.quantity_text, step) {
            change_input(
                input,
                generation,
                buyer::change_quantity(&current, next.to_string()),
            );
        }
    });
    let edit_quantity = Callback::new(move |text: String| {
        if locked.get_untracked() {
            return;
        }
        let current = input.get_untracked();
        if current.quantity_text != text {
            change_input(input, generation, buyer::change_quantity(&current, text));
        }
    });
    let (currency, set_currency) = signal(
        input
            .get_untracked()
            .request
            .currency_code
            .unwrap_or_default(),
    );
    Effect::new(move |_| {
        let current = input.get();
        let current = current.request.currency_code.unwrap_or_default();
        if currency.get_untracked() != current {
            set_currency.set(current);
        }
    });
    let currency_options = Signal::derive(move || {
        let mut options = vec![SelectOption::new("", labels.get_value().not_selected)];
        options.extend(
            view_model
                .get()
                .currencies
                .into_iter()
                .map(|currency| SelectOption::new(currency.clone(), currency)),
        );
        options
    });
    let purchase_disabled = Signal::derive(move || {
        !interactive.get()
            || generation.get() == u64::MAX
            || link_error.get()
            || saved_href
                .get()
                .as_ref()
                .is_none_or(|(saved_cycle, saved, _)| {
                    *saved_cycle != cycle.get() || saved != &href.get()
                })
            || !cart.can_write()
            || !view_model.get().can_purchase
    });
    let added =
        RwSignal::new(None::<(BuyerQuoteCycle, rustok_cart_storefront::BuyerCartAddReceipt)>);
    let checkout_href = move || {
        let (submitted_cycle, receipt) = added.try_get()??;
        if cycle.try_get() != Some(submitted_cycle) {
            return None;
        }
        snapshot.with_value(|snapshot| {
            input.with(|input| {
                let variant = buyer::selected_variant(&snapshot.product, &input.values)?;
                cart.confirmed_checkout_href(&receipt, &snapshot.product.id, &variant.id)
            })
        })
    };
    let add = move || {
        if purchase_disabled.get_untracked() {
            return;
        }
        let view = view_model.get_untracked();
        let Some(request) = view.request else {
            return;
        };
        let Some(observation) = quote.get_untracked().flatten() else {
            return;
        };
        let Some(context) = observation.quote.and_then(|quote| quote.resolution_context) else {
            return;
        };
        let submitted_cycle = cycle.get_untracked();
        leptos::task::spawn_local(async move {
            // spawn_local may start after another input/auth/policy transition. Do not send
            // a quote selected by a previous cycle, even when the eventual values look equal.
            if cycle.try_get_untracked() != Some(submitted_cycle)
                || purchase_disabled.try_get_untracked() != Some(false)
            {
                return;
            }
            let _ = added.try_set(None);
            let receipt = cart
                .add_variant(
                    request.product_id,
                    request.variant_id,
                    context,
                    request.locale,
                )
                .await;
            if let Some(receipt) = receipt
                && cycle.try_get_untracked() == Some(submitted_cycle)
                && cart.quote_context_ready_untracked()
            {
                if added.try_set(Some((submitted_cycle, receipt))).is_none() {
                    cart.open_confirmed_drawer();
                }
            }
        });
    };
    view! {
        <section node_ref=buyer_section class="min-w-0 space-y-4" data-product-buyer="true">
            <div aria-busy=move || cfg!(target_arch = "wasm32") && quote.get().is_none()>
                <Suspense fallback=|| view! { <p id="product-buyer-status" aria-live="polite">"…"</p> }>
                    {move || Suspend::new(async move {
                        if cfg!(target_arch = "wasm32") {
                            quote.await;
                        }
                        view! {
                            <div aria-live="polite" aria-atomic="true" class="space-y-2">
                                {move || view_model.get().price.map(|price| view! {
                                    <div class="flex flex-wrap items-baseline gap-x-3 gap-y-1">
                                        <p class="text-3xl font-bold text-foreground tabular-nums">{price.current}</p>
                                        {price.compare_at.map(|(amount, label)| view! {
                                            <span class="sr-only">{label}</span>
                                            <del aria-hidden="true" class="text-base text-muted-foreground tabular-nums">{amount}</del>
                                        })}
                                        {price.discount.map(|discount| view! {
                                            <span class="text-sm font-semibold text-foreground tabular-nums">{discount}</span>
                                        })}
                                    </div>
                                })}
                                <p id="product-buyer-status" class="text-sm text-muted-foreground">{move || view_model.get().status}</p>
                                {move || view_model.get().observed_at.map(|time| view! {
                                    <p class="text-xs text-muted-foreground">{labels.get_value().observation}" "<time datetime=time.clone()>{time.clone()}</time></p>
                                })}
                            </div>
                        }
                    })}
                </Suspense>
            </div>
            <ProductAvailability availability=availability locale=availability_locale.clone() />
            {move || (!interactive.get()).then(|| view! { <Alert>{labels.get_value().javascript}</Alert> })}
            <div class="space-y-3">
                <For each=move || snapshot.with_value(|snapshot| snapshot.product.variant_axes.clone()) key=|axis| axis.attribute_id.clone()
                    children=move |axis| view! { <BuyerAxisControl snapshot input generation attribute_id=axis.attribute_id label=axis.name locked sync_share_link buyer_axes /> } />
            </div>
            <div class="max-w-xs space-y-2" on:change=move |event| {
                    let next = buyer::change_currency(&input.get_untracked(), event_target_value(&event));
                    if let Some(refresh) = refresh_recommendations {
                        refresh.run(next.request.currency_code.clone());
                    }
                    change_input(input, generation, next);
                }>
                <Label r#for="product-buyer-currency">{labels.get_value().currency}</Label>
                <Select id="product-buyer-currency" options=currency_options value=currency set_value=set_currency disabled=locked />
            </div>
            <div class="flex flex-col items-start gap-3 border-t border-border pt-4 sm:flex-row sm:flex-wrap sm:items-end"
                aria-busy=move || cart.busy.try_get().unwrap_or(true)>
                <div class="min-w-0 space-y-2">
                    <Label r#for="product-buyer-quantity">{labels.get_value().quantity}</Label>
                    <div class="grid max-w-52 grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-1">
                        <Button
                            variant=ButtonVariant::Outline
                            class="size-11! shrink-0 p-0! text-lg"
                            aria_label=labels.get_value().decrease_quantity
                            attr:aria-controls="product-buyer-quantity"
                            disabled=decrease_disabled
                            on_click=Box::new(move || step_quantity.run(QuantityStep::Decrease))
                        ><span aria-hidden="true">"−"</span></Button>
                        <Input
                            id="product-buyer-quantity" input_mode="numeric" described_by="product-buyer-status"
                            class="h-11! min-w-0 text-center tabular-nums"
                            derived_value=quantity on_change=edit_quantity render_value=true
                            invalid=Signal::derive(move || !view_model.get().quantity_valid) disabled=locked
                        />
                        <Button
                            variant=ButtonVariant::Outline
                            class="size-11! shrink-0 p-0! text-lg"
                            aria_label=labels.get_value().increase_quantity
                            attr:aria-controls="product-buyer-quantity"
                            disabled=increase_disabled
                            on_click=Box::new(move || step_quantity.run(QuantityStep::Increase))
                        ><span aria-hidden="true">"+"</span></Button>
                    </div>
                </div>
                <Button class="h-11!" on_click=Box::new(add) disabled=purchase_disabled
                    loading=Signal::derive(move || cart.busy.try_get().unwrap_or(true))>{labels.get_value().add}</Button>
            </div>
            {move || {
                let session = cart.session.get();
                let is_added = session.phase == rustok_cart_storefront::core::BuyerCartPhase::Added;
                if is_added && added.with(|receipt| receipt.as_ref().map(|(cycle, _)| *cycle)) != Some(cycle.get()) {
                    return None;
                }
                let notice = session.notice(
                    snapshot.with_value(|snapshot| snapshot.route.locale.clone()).as_deref()
                )?;
                Some(if is_added {
                    view! {
                        <div class="flex flex-wrap items-center gap-3 rounded-lg border border-border bg-muted/40 p-3">
                            <p role="status" class="text-sm font-medium text-foreground">{notice}</p>
                            {move || cart.can_open_confirmed_drawer().then(|| view! {
                                <Button variant=ButtonVariant::Outline
                                    on_click=Box::new(move || { cart.open_confirmed_drawer(); })>
                                    {labels.get_value().open_cart}
                                </Button>
                            })}
                            {move || checkout_href().map(|href| {
                                let displayed_href = href.clone();
                                view! {
                                    <a
                                        href=href
                                        class=button_classes(ButtonVariant::Default, Size::Md, None)
                                        on:click=move |event| {
                                            if untrack(checkout_href).as_deref() != Some(displayed_href.as_str()) {
                                                event.prevent_default();
                                            }
                                        }
                                    >{labels.get_value().checkout}</a>
                                }
                            })}
                        </div>
                    }.into_any()
                } else {
                    view! { <Alert>{notice}</Alert> }.into_any()
                })
            }}
            <ProductSku sku=sku locale=availability_locale />
            {move || (cart.quote_context_ready() && link_error.get()).then(|| view! { <Alert>{labels.get_value().link_error}</Alert> })}
            <div class="flex flex-wrap gap-2">
                {move || view_model.get().unavailable.then(|| view! { <Button variant=ButtonVariant::Outline disabled=locked on_click=Box::new(move || generation.update(|value| *value = value.saturating_add(1)))>{labels.get_value().retry}</Button> })}
                {move || view_model.get().preview.then(|| view! { <Button variant=ButtonVariant::Outline disabled=locked on_click=Box::new(move || change_input(input, generation, buyer::ordinary_context(&input.get_untracked())))>{labels.get_value().ordinary}</Button> })}
                {move || cart.session.get().cart.map(|cart| {
                    let href = snapshot.with_value(|snapshot| buyer::cart_context_href(&snapshot.route, &snapshot.product, &input.get(), &cart));
                    match href {
                        Some(href) => view! { <a href=href class="text-sm underline">{labels.get_value().use_cart_context}</a> }.into_any(),
                        None => view! { <p role="status">{labels.get_value().cart_locale}</p> }.into_any(),
                    }
                })}
                {move || cart.session.get().cart_id.map(|id| view! { <a class="text-sm underline" href=snapshot.with_value(|snapshot| buyer::cart_href(&snapshot.route, &id))>{labels.get_value().inspect_cart}</a> })}
                {move || cart.session.get().can_inspect().then(|| view! { <Button variant=ButtonVariant::Outline disabled=Signal::derive(move || !interactive.get() || !cart.can_reset()) on_click=Box::new(move || cart.inspect())>{labels.get_value().inspect_cart}</Button> })}
                <Button variant=ButtonVariant::Outline disabled=Signal::derive(move || !interactive.get() || !cart.can_reset()) on_click=Box::new(move || cart.reset_reference())>{labels.get_value().reset_cart}</Button>
                {move || {
                    let desired = href.get();
                    let actual = if !interactive.get() {
                        Some(desired.clone())
                    } else if cart.quote_context_ready() {
                        saved_href.get().and_then(|(saved_cycle, saved, actual)| {
                            (saved_cycle == cycle.get() && saved == desired).then_some(actual)
                        })
                    } else {
                        None
                    };
                    actual.map(|actual| view! {
                        <a class="text-sm underline" href=actual>{labels.get_value().selection_link}</a>
                    })
                }}
            </div>
        </section>
    }.into_any()
}

#[component]
pub(super) fn ProductAvailability(
    #[prop(into)] availability: Signal<Option<buyer::Availability>>,
    locale: Option<String>,
) -> impl IntoView {
    view! {
        <div role="status" aria-atomic="true">
            {move || availability.get().map(|availability| {
                let variant = match availability {
                    buyer::Availability::InStock => BadgeVariant::Success,
                    buyer::Availability::OutOfStock => BadgeVariant::Destructive,
                    buyer::Availability::AvailableToOrder => BadgeVariant::Info,
                    buyer::Availability::QuantityUnavailable => BadgeVariant::Warning,
                };
                let label = availability.label(locale.as_deref());
                view! { <Badge variant=variant size=Size::Sm>{label}</Badge> }
            })}
        </div>
    }
}

#[component]
pub(super) fn ProductSku(
    #[prop(into)] sku: Signal<Option<String>>,
    locale: Option<String>,
) -> impl IntoView {
    let label = StoredValue::new(buyer::labels(locale.as_deref()).sku);
    move || {
        sku.get().map(|sku| view! {
        <p class="text-sm text-muted-foreground [overflow-wrap:anywhere]">
            {label.get_value()}": "<bdi dir="auto" class="font-mono text-foreground">{sku}</bdi>
        </p>
    })
    }
}

#[component]
fn BuyerAxisControl(
    snapshot: StoredValue<ProductBuyerSnapshot>,
    input: RwSignal<BuyerInput>,
    generation: RwSignal<u64>,
    attribute_id: String,
    label: String,
    locked: Signal<bool>,
    sync_share_link: Callback<()>,
    buyer_axes: Memo<Vec<buyer::BuyerAxisView>>,
) -> impl IntoView {
    let group_id = format!("product-axis-{attribute_id}");
    let attribute_id = StoredValue::new(attribute_id);
    let axis_view = Memo::new(move |_| {
        buyer_axes.with(|axes| {
            axes.iter()
                .find(|axis| axis.attribute_id == attribute_id.get_value())
                .cloned()
        })
    });
    let clear_label = StoredValue::new(
        snapshot
            .with_value(|snapshot| buyer::labels(snapshot.route.locale.as_deref()).not_selected),
    );
    let choices = Signal::derive(move || {
        let mut choices = vec![(String::new(), clear_label.get_value())];
        axis_view.with(|axis| {
            if let Some(axis) = axis {
                choices.extend(
                    axis.options
                        .iter()
                        .map(|option| (option.value.clone(), option.label.clone())),
                );
            }
        });
        choices
    });
    view! {
        <fieldset id=group_id class="min-w-0">
            <legend class="mb-2 text-sm font-medium text-foreground">{label}</legend>
            <div class="flex flex-wrap gap-2">
                <For
                    each=move || choices.get()
                    key=|(id, _)| id.clone()
                    children=move |(id, label)| {
                        let checked_id = id.clone();
                        let disabled_id = id.clone();
                        let photo_id = id.clone();
                        let disabled = Signal::derive(move || {
                            locked.get() || (!disabled_id.is_empty() && axis_view.with(|axis| {
                                axis.as_ref().and_then(|axis| {
                                    axis.options.iter().find(|option| option.value == disabled_id)
                                }).is_none_or(|option| option.disabled)
                            }))
                        });
                        view! {
                            <Button
                                size=Size::Sm
                                variant=ButtonVariant::Outline
                                class="h-auto! min-h-10 max-w-full whitespace-normal! break-words text-start aria-pressed:border-primary aria-pressed:bg-accent aria-pressed:text-accent-foreground"
                                attr:aria-pressed=move || axis_view.with(|axis| {
                                    axis.as_ref().is_some_and(|axis| axis.value == checked_id).to_string()
                                })
                                disabled=disabled
                                on_click=Box::new(move || {
                                    let current = input.get_untracked();
                                    if current.values.get(&attribute_id.get_value()).map_or("", String::as_str) == id {
                                        return;
                                    }
                                    let next = snapshot.with_value(|snapshot| {
                                        buyer::pick_axis(&snapshot.product, &current, &attribute_id.get_value(), &id)
                                    });
                                    if let Ok(next) = next {
                                        change_input(input, generation, next);
                                        sync_share_link.run(());
                                    }
                                })
                            >
                                {move || axis_view.with(|axis| {
                                    axis.as_ref().and_then(|axis| axis.options.iter()
                                        .find(|option| option.value == photo_id))
                                        .and_then(|option| option.image_url.clone())
                                }).map(|url| view! {
                                    <img
                                        src=url alt="" aria-hidden="true"
                                        width="32" height="32" loading="lazy"
                                        class="size-8 shrink-0 rounded border border-border bg-background object-contain"
                                    />
                                })}
                                <span class="min-w-0">{label}</span>
                            </Button>
                        }
                    }
                />
            </div>
        </fieldset>
    }
}

#[cfg(target_arch = "wasm32")]
pub fn mount_product_buyer(
    root: web_sys::HtmlElement,
    tenant_slug: &str,
    current_query: &std::collections::BTreeMap<String, String>,
    cart: rustok_cart_storefront::BuyerCartController,
) -> Result<Box<dyn FnOnce()>, String> {
    let encoded = root
        .get_attribute("data-product-buyer-snapshot")
        .ok_or_else(|| "Missing product buyer snapshot".to_string())?;
    let snapshot = buyer::decode_snapshot(&encoded)
        .map_err(|_| "Invalid product buyer snapshot".to_string())?;
    if snapshot.tenant_slug != tenant_slug {
        return Err("Product buyer tenant does not match the storefront".to_string());
    }
    if &snapshot.route.query != current_query {
        return Err("Product buyer route changed before the client mounted".to_string());
    }
    let (refresh, clean_recommendations) =
        super::recommendations::client::mount(&root, &snapshot, cart).unzip();
    root.set_inner_html("");
    let handle = mount_to(root, move || {
        provide_context(cart);
        if let Some(refresh) = refresh {
            provide_context(Callback::new(move |currency| {
                refresh.change_currency(currency)
            }));
        }
        view! { <ProductBuyerInteraction snapshot /> }
    });
    Ok(Box::new(move || {
        if let Some(clean_recommendations) = clean_recommendations {
            clean_recommendations();
        }
        drop(handle);
    }))
}
