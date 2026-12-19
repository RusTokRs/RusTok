//! Inline, owner-local presentation for already admitted product relations.

use leptos::prelude::*;
use rustok_ui_leptos::{Card, CardContent};
use serde::{Deserialize, Serialize};

mod i18n {
    rustok_ui_i18n::declare_module_i18n!();
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RelatedProductImage {
    #[serde(rename = "mediaId")]
    pub media_id: uuid::Uuid,
    pub url: String,
    #[serde(rename = "altText")]
    pub alt_text: Option<String>,
    pub position: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecommendationPrice {
    pub currency_code: String,
    pub amount: String,
    pub compare_at_amount: Option<String>,
    pub on_sale: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RelatedProduct {
    pub id: uuid::Uuid,
    pub title: String,
    pub handle: String,
    pub image: Option<RelatedProductImage>,
    #[serde(rename = "priceFrom", default, skip_serializing_if = "Option::is_none")]
    pub price_from: Option<RecommendationPrice>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProductRecommendations {
    pub related: Vec<RelatedProduct>,
    pub accessories: Vec<RelatedProduct>,
}

#[derive(Clone, Copy, Default)]
pub enum RecommendationKind {
    #[default]
    Related,
    Accessories,
}

/// Product supplies the canonical route for each related card.
#[derive(Clone, Debug)]
pub struct RelatedProductLink {
    pub product: RelatedProduct,
    pub href: String,
}

#[component]
pub fn RelatedProducts(
    items: Vec<RelatedProductLink>,
    locale: Option<String>,
    #[prop(default = RecommendationKind::Related)] kind: RecommendationKind,
) -> impl IntoView {
    if items.is_empty() {
        return ().into_any();
    }
    let (key, fallback) = match kind {
        RecommendationKind::Related => ("product-relations-storefront-heading", "Related products"),
        RecommendationKind::Accessories => {
            ("product-relations-storefront-accessories", "Accessories")
        }
    };
    let heading = i18n::t(locale.as_deref(), key, fallback);
    let aria_label = heading.clone();

    view! {
        <section class="min-w-0 space-y-3" aria-label=aria_label>
            <h4 class="text-lg font-semibold text-foreground">{heading}</h4>
            <ul role="list" class="grid grid-cols-2 gap-3 md:grid-cols-3 lg:grid-cols-4">
                {items.into_iter().map(|item| {
                    let product = item.product;
                    let price = product.price_from.map(|price| {
                        let current = format!("{} {}", price.amount, price.currency_code);
                        let mut args = rustok_ui_i18n::FluentArgs::new();
                        args.set("price", current.as_str());
                        let current = i18n::format(
                            locale.as_deref(),
                            "product-relations-storefront-price-from",
                            Some(&args),
                            &format!("From {current}"),
                        );
                        let compare = price.compare_at_amount.filter(|_| price.on_sale)
                            .map(|amount| format!("{amount} {}", price.currency_code));
                        (current, compare)
                    });
                    view! {
                        <li class="min-w-0">
                            <Card class="h-full gap-0! overflow-hidden py-0!">
                                <a href=item.href class="group block h-full rounded-xl focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-ring">
                                    <div class="aspect-[4/3] overflow-hidden bg-muted">
                                        {product.image.filter(|image| !image.url.trim().is_empty()).map(|image| view! {
                                            <img src=image.url alt=image.alt_text.unwrap_or_default() loading="lazy" class="h-full w-full object-contain" />
                                        })}
                                    </div>
                                    <CardContent class="px-3! py-3">
                                        <p class="break-words text-sm font-semibold text-foreground group-hover:underline">{product.title}</p>
                                        {price.map(|(current, compare)| view! {
                                            <div class="mt-2 flex flex-wrap items-baseline gap-x-2">
                                                <span class="break-words text-sm font-bold tabular-nums text-card-foreground">{current}</span>
                                                {compare.map(|previous| view! {
                                                    <del class="text-xs tabular-nums text-muted-foreground">{previous}</del>
                                                })}
                                            </div>
                                        })}
                                    </CardContent>
                                </a>
                            </Card>
                        </li>
                    }
                }).collect_view()}
            </ul>
        </section>
    }.into_any()
}
