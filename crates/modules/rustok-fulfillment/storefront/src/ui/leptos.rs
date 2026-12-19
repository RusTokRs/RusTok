use leptos::prelude::*;
use rustok_ui_core::UiRouteContext;

use crate::core::{
    SelectShippingOptionRequest, ShippingSelectionLabels, build_select_shipping_option_request,
    confirmed_shipping_option, delivery_group_key, delivery_groups_addressable,
    format_line_items_label, format_provider_label, format_shipping_option_price,
    is_shipping_option_selected, selection_action_label,
};
use crate::model::{StorefrontDeliveryGroup, StorefrontShippingOption};

#[component]
pub fn FulfillmentView() -> impl IntoView {
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let locale = locale.as_deref();
    let busy = RwSignal::new(false).read_only();
    let on_select_shipping_option = Callback::new(|_: SelectShippingOptionRequest| {});
    let delivery_groups = Vec::<StorefrontDeliveryGroup>::new();
    let labels = ShippingSelectionLabels::resolve(locale);

    view! {
        <FulfillmentShippingSelectionPanel
            delivery_groups
            labels
            busy
            on_select_shipping_option
        />
    }
}

#[component]
pub fn FulfillmentShippingHandoffNotice(message: String) -> impl IntoView {
    let display_message = if message.trim().is_empty() {
        let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
        crate::i18n::t(
            locale.as_deref(),
            "fulfillment.shipping.handoff",
            "Shipping options and fulfillment details stay in fulfillment-owned UI.",
        )
    } else {
        message
    };
    view! {
        <div class="mt-6 rounded-2xl border border-dashed border-border px-4 py-3 text-sm text-muted-foreground">
            {display_message}
        </div>
    }
}

#[component]
pub fn FulfillmentDeliveryCountry(
    current_country: Option<String>,
    busy: ReadSignal<bool>,
    on_change_country: Callback<String>,
) -> impl IntoView {
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let locale = locale.as_deref();
    let t = |key, fallback| crate::i18n::t(locale, key, fallback);
    let label = t(
        "fulfillment-delivery-countryCode",
        "Delivery country (2-letter code)",
    );
    let action = t("fulfillment-delivery-countryApply", "Update delivery");
    let hint = t(
        "fulfillment-delivery-countryHint",
        "For example, US. Changing the country resets the selected shipping rates.",
    );
    let current_country =
        current_country.and_then(|value| crate::core::normalize_delivery_country(&value));
    let confirmed = StoredValue::new(current_country.clone());
    let (draft, set_draft) = signal(current_country.unwrap_or_default());
    let requested = Signal::derive(move || {
        crate::core::normalize_delivery_country(&draft.get())
            .filter(|country| Some(country) != confirmed.get_value().as_ref())
    });
    view! {
        <div class="mt-6 space-y-2 rounded-xl border border-border p-4">
            <label for="checkout-delivery-country" class="block text-sm font-semibold">{label}</label>
            <div class="flex flex-wrap items-center gap-2">
                <input id="checkout-delivery-country" name="countryCode" autocomplete="country"
                    maxlength="2" autocapitalize="characters" aria-describedby="checkout-delivery-country-hint"
                    class="w-20 rounded-xl border border-input bg-background px-3 py-2 text-sm focus-visible:outline-2 focus-visible:outline-ring"
                    prop:value=move || draft.get()
                    disabled=move || busy.get()
                    on:input=move |event| set_draft.set(event_target_value(&event).to_ascii_uppercase())
                />
                <button type="button" class="rounded-lg border border-border px-3 py-2 text-sm font-medium hover:bg-accent disabled:opacity-50"
                    disabled=move || busy.get() || requested.get().is_none()
                    on:click=move |_| {
                        if !busy.get_untracked() {
                            if let Some(country) = requested.get_untracked() {
                                on_change_country.run(country);
                            }
                        }
                    }
                >{action}</button>
            </div>
            <p id="checkout-delivery-country-hint" class="text-xs text-muted-foreground">{hint}</p>
        </div>
    }
}

#[component]
pub fn FulfillmentShippingSelectionPanel(
    delivery_groups: Vec<StorefrontDeliveryGroup>,
    labels: ShippingSelectionLabels,
    busy: ReadSignal<bool>,
    on_select_shipping_option: Callback<SelectShippingOptionRequest>,
) -> impl IntoView {
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    if delivery_groups.is_empty() || !delivery_groups_addressable(&delivery_groups) {
        let message = if delivery_groups.is_empty() {
            labels.empty
        } else {
            crate::i18n::t(
                locale.as_deref(),
                "fulfillment-shipping-groupsUnavailable",
                "Delivery groups could not be confirmed. Refresh checkout before choosing delivery.",
            )
        };
        return view! {
            <section class="mt-6 rounded-3xl border border-dashed border-border p-6">
                <div class="text-xs font-medium uppercase tracking-[0.18em] text-muted-foreground">{labels.badge}</div>
                <h4 class="mt-2 text-lg font-semibold text-card-foreground">{labels.title}</h4>
                <p class="mt-2 text-sm text-muted-foreground">{message}</p>
            </section>
        }
        .into_any();
    }

    view! {
        <section class="mt-6 rounded-3xl border border-border bg-card p-6">
            <div class="space-y-2">
                <div class="text-xs font-medium uppercase tracking-[0.18em] text-muted-foreground">{labels.badge.clone()}</div>
                <h4 class="text-lg font-semibold text-card-foreground">{labels.title.clone()}</h4>
                <p class="text-sm text-muted-foreground">{labels.subtitle.clone()}</p>
            </div>
            <div class="mt-5 grid gap-4">
                <For
                    each=move || delivery_groups.clone()
                    key=|group| delivery_group_key(group)
                    children=move |group| {
                        view! {
                            <DeliveryGroupCard
                                group
                                labels=labels.clone()
                                busy
                                on_select_shipping_option
                            />
                        }
                    }
                />
            </div>
        </section>
    }
    .into_any()
}

#[component]
fn DeliveryGroupCard(
    group: StorefrontDeliveryGroup,
    labels: ShippingSelectionLabels,
    busy: ReadSignal<bool>,
    on_select_shipping_option: Callback<SelectShippingOptionRequest>,
) -> impl IntoView {
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let has_confirmed_selection = confirmed_shipping_option(&group).is_some();
    let has_options = group
        .available_shipping_options
        .iter()
        .any(|option| option.active);
    let selected_expired = group.selected_shipping_option_id.is_some() && !has_confirmed_selection;
    let status = if !has_options {
        Some(crate::i18n::t(
            locale.as_deref(),
            "fulfillment-shipping-noOptions",
            "No delivery options are available for this group.",
        ))
    } else if selected_expired {
        Some(crate::i18n::t(
            locale.as_deref(),
            "fulfillment-shipping-selectionExpired",
            "The previous delivery option is no longer available. Choose another one.",
        ))
    } else {
        None
    };
    let group_for_clear = group.clone();
    let clear_label = crate::i18n::t(
        locale.as_deref(),
        "fulfillment-shipping-clear",
        "Clear delivery selection",
    );
    let select_clear = move |_| {
        on_select_shipping_option.run(build_select_shipping_option_request(&group_for_clear, None));
    };
    let stored_group = StoredValue::new(group.clone());
    let group_label = labels.group_label.clone();
    let line_items_label = format_line_items_label(&labels.line_items_label, group.line_item_count);
    let option_labels = labels.clone();

    view! {
        <article class="rounded-2xl border border-border bg-background p-5">
            <div class="flex flex-wrap items-start justify-between gap-3">
                <div>
                    <div class="text-xs font-medium uppercase tracking-[0.18em] text-muted-foreground">{group_label}</div>
                    <h5 class="mt-1 text-base font-semibold text-card-foreground">{group.shipping_profile_slug.clone()}</h5>
                </div>
                <div class="rounded-full border border-border px-3 py-1 text-xs text-muted-foreground">
                    {line_items_label}
                </div>
            </div>
            <div class="mt-4 grid gap-3">
                {status.map(|message| view! { <p role="status" class="text-sm text-muted-foreground">{message}</p> })}
                <For
                    each=move || stored_group.with_value(|g| {
                        g.available_shipping_options.iter().filter(|option| option.active).cloned().collect::<Vec<_>>()
                    })
                    key=|option| option.id.clone()
                    children=move |option| {
                        let group_val = stored_group.get_value();
                        let selected_id_opt = group_val.selected_shipping_option_id.clone();
                        view! {
                            <ShippingOptionButton
                                group=group_val
                                option
                                selected_shipping_option_id=selected_id_opt
                                labels=option_labels.clone()
                                busy
                                on_select_shipping_option
                            />
                        }
                    }
                />
                {has_confirmed_selection.then(|| view! {
                    <button
                        type="button"
                        class="justify-self-start rounded px-1 text-sm text-muted-foreground underline underline-offset-2 hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-50"
                        disabled=move || busy.get()
                        on:click=select_clear
                    >
                        {clear_label}
                    </button>
                })}
            </div>
        </article>
    }
}

#[component]
fn ShippingOptionButton(
    group: StorefrontDeliveryGroup,
    option: StorefrontShippingOption,
    selected_shipping_option_id: Option<String>,
    labels: ShippingSelectionLabels,
    busy: ReadSignal<bool>,
    on_select_shipping_option: Callback<SelectShippingOptionRequest>,
) -> impl IntoView {
    let is_selected =
        is_shipping_option_selected(selected_shipping_option_id.as_deref(), &option.id);
    let option_for_click = option.clone();
    let group_for_click = group.clone();
    let on_click = move |_| {
        on_select_shipping_option.run(build_select_shipping_option_request(
            &group_for_click,
            Some(option_for_click.id.clone()),
        ));
    };
    let provider_label = format_provider_label(&labels.provider_label, &option.provider_id);
    let price_label = format_shipping_option_price(&option.amount, &option.currency_code);
    let action_label = selection_action_label(is_selected, &labels).to_string();

    view! {
        <button
            type="button"
            class=if is_selected {
                "rounded-xl border border-primary bg-primary/5 px-4 py-3 text-left text-sm"
            } else {
                "rounded-xl border border-border px-4 py-3 text-left text-sm transition hover:bg-muted focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-50"
            }
            aria-pressed=is_selected.to_string()
            disabled=move || busy.get() || is_selected
            on:click=on_click
        >
            <div class="flex items-start justify-between gap-3">
                <div>
                    <div class="font-medium text-card-foreground">{option.name}</div>
                    <div class="mt-1 text-xs text-muted-foreground">{provider_label}</div>
                </div>
                <div class="text-right">
                    <div class="font-semibold text-card-foreground">{price_label}</div>
                    <div class="mt-1 text-xs text-muted-foreground">{action_label}</div>
                </div>
            </div>
        </button>
    }
}
