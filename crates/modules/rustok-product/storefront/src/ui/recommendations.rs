//! Product mounts live recommendation rails beside its buyer controls.
use leptos::prelude::*;
use rustok_product_relations_storefront::{
    ProductRecommendations, RecommendationKind, RelatedProducts,
};

pub(super) fn rails(
    route_base: String,
    locale: Option<String>,
    currency: Option<String>,
    recommendations: ProductRecommendations,
) -> impl IntoView {
    let related =
        crate::core::related_product_links(&route_base, currency.clone(), recommendations.related);
    let accessories =
        crate::core::related_product_links(&route_base, currency, recommendations.accessories);
    view! {
        <RelatedProducts items=accessories locale=locale.clone() kind=RecommendationKind::Accessories />
        <RelatedProducts items=related locale />
    }
}

#[cfg(target_arch = "wasm32")]
pub(super) mod client {
    use super::*;
    use crate::core::buyer::{BuyerQuoteCycle, ProductBuyerSnapshot};
    use rustok_cart_storefront::BuyerCartController;
    use web_sys::wasm_bindgen::JsCast;

    #[derive(Clone)]
    struct Display {
        mounted: bool,
        generation: u64,
        currency: Option<String>,
        settled: Option<(BuyerQuoteCycle, ProductRecommendations)>,
    }

    #[derive(Clone)]
    pub(in crate::ui) struct RecommendationRefresh {
        display: ArcRwSignal<Display>,
        product_id: uuid::Uuid,
        locale: Option<String>,
        cart: BuyerCartController,
    }

    fn scope_stamp(cart: BuyerCartController) -> BuyerQuoteCycle {
        BuyerQuoteCycle {
            input: 0,
            scope: cart.generation(),
            capability: cart.capability_generation(),
            auth: cart.auth_generation(),
        }
    }

    impl RecommendationRefresh {
        pub(in crate::ui) fn change_currency(&self, currency: Option<String>) {
            let currency = crate::catalog_controls::normalize_currency_code(currency);
            let mut ticket = None;
            self.display.update(|state| {
                if state.mounted && state.currency != currency {
                    state.currency = currency.clone();
                    state.generation = state.generation.saturating_add(1);
                    state.settled = None;
                    ticket = (state.generation < u64::MAX).then_some(state.generation);
                }
            });
            let Some(ticket) = ticket else {
                return;
            };
            if !self.cart.quote_context_ready_untracked() {
                return;
            }
            let owner = self.clone();
            let stamp = untrack(|| scope_stamp(owner.cart));
            leptos::task::spawn_local(async move {
                if !owner.current(ticket, currency.as_deref(), stamp) {
                    return;
                }
                let Ok(products) = crate::transport::refresh_recommendation_prices(
                    owner.product_id,
                    owner.locale.clone(),
                    currency.clone(),
                )
                .await
                else {
                    return;
                };
                if owner.current(ticket, currency.as_deref(), stamp) {
                    owner
                        .display
                        .update(|state| state.settled = Some((stamp, products)));
                }
            });
        }

        fn current(&self, ticket: u64, currency: Option<&str>, stamp: BuyerQuoteCycle) -> bool {
            self.display.with_untracked(|state| {
                state.mounted && state.generation == ticket && state.currency.as_deref() == currency
            }) && self.cart.quote_context_ready_untracked()
                && untrack(|| scope_stamp(self.cart)) == stamp
        }
    }

    pub(in crate::ui) fn mount(
        buyer_root: &web_sys::HtmlElement,
        snapshot: &ProductBuyerSnapshot,
        cart: BuyerCartController,
    ) -> Option<(RecommendationRefresh, Box<dyn FnOnce()>)> {
        let article = buyer_root.closest("[data-product-detail-id]").ok()??;
        let article_id = article.get_attribute("data-product-detail-id")?;
        if article_id != snapshot.product.id {
            return None;
        }
        let root = article
            .query_selector("[data-product-recommendations-seed]")
            .ok()??
            .dyn_into::<web_sys::HtmlElement>()
            .ok()?;
        let encoded = root.get_attribute("data-product-recommendations-seed")?;
        if encoded.len() > 2 * 1024 * 1024 {
            return None;
        }
        let seed: ProductRecommendations = serde_json::from_str(&encoded).ok()?;
        let product_id = uuid::Uuid::parse_str(&snapshot.product.id).ok()?;
        let route = &snapshot.route;
        let route_base = route.module_route_base(&crate::core::resolve_route_segment(
            route.route_segment.as_deref(),
        ));
        let locale = route.locale.clone();
        let display = ArcRwSignal::new(Display {
            mounted: true,
            generation: 0,
            currency: snapshot.input.currency_code.clone(),
            settled: None,
        });
        let read_display = display.clone();
        let seed_stamp = scope_stamp(cart);
        let handle = {
            root.set_inner_html("");
            mount_to(root, move || {
                move || {
                    let display = read_display.get();
                    let projected = if display.generation == 0
                        && cart.quote_context_ready()
                        && scope_stamp(cart) == seed_stamp
                    {
                        seed.clone()
                    } else {
                        let fresh = display
                            .settled
                            .as_ref()
                            .filter(|(stamp, _)| {
                                cart.quote_context_ready() && scope_stamp(cart) == *stamp
                            })
                            .map(|(_, recommendations)| recommendations);
                        crate::core::reprice_recommendation_cards(
                            &seed,
                            fresh,
                            display.currency.as_deref(),
                        )
                    };
                    rails(
                        route_base.clone(),
                        locale.clone(),
                        display.currency,
                        projected,
                    )
                }
            })
        };
        let refresh = RecommendationRefresh {
            display: display.clone(),
            product_id,
            locale: snapshot.route.locale.clone(),
            cart,
        };
        Some((
            refresh,
            Box::new(move || {
                display.update(|state| state.mounted = false);
                drop(handle);
            }),
        ))
    }
}
