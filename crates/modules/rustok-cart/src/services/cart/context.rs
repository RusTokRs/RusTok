//! One Cart-owned transaction for context and prepared unit prices. Pricing is observed by
//! Commerce beforehand; tax/shipping recalculation retains its existing transactional boundary.

use crate::pricing_context_guard::CartPricingLockedProof;
use chrono::Utc;
use sea_orm::{ActiveModelTrait, ConnectionTrait, Set, TransactionTrait};

use super::CartService;
use super::helpers::*;
use super::pricing::{PricingCoverage, apply_pricing_updates};
use crate::{
    CartContextPricing, CartContextUpdateRequest, CartError, CartResponse, CartResult,
    UpdateCartContextInput, entities,
};

pub(super) use rustok_cart_ports::normalize_context_input;

pub(super) fn ensure_preserved_price_basis(
    cart: &entities::cart::Model,
    input: &UpdateCartContextInput,
    has_lines: bool,
) -> CartResult<()> {
    let current = crate::pricing_context_guard::pricing_scope_from_model(cart);
    let target = current.clone().with_input(input);
    if has_lines && !current.same_price_basis(&target) {
        return Err(CartError::PricingContextChanged);
    }
    Ok(())
}

pub(super) async fn apply_context_input<C: ConnectionTrait>(
    conn: &C,
    cart: &entities::cart::Model,
    input: &UpdateCartContextInput,
) -> CartResult<entities::cart::Model> {
    let mut active: entities::cart::ActiveModel = cart.clone().into();
    active.email = Set(input.email.clone());
    active.region_id = Set(input.region_id);
    active.country_code = Set(input.country_code.clone());
    active.locale_code = Set(input.locale_code.clone());
    active.selected_shipping_option_id = Set(input.selected_shipping_option_id);
    active.updated_at = Set(Utc::now().into());
    let updated = active.update(conn).await?;
    apply_shipping_selection_patch(conn, cart, input).await?;
    Ok(updated)
}

impl CartService {
    #[tracing::instrument(skip(self, request))]
    pub async fn update_context(
        &self,
        tenant_id: uuid::Uuid,
        request: CartContextUpdateRequest,
    ) -> CartResult<CartResponse> {
        let CartContextUpdateRequest {
            cart_id,
            expected_default_locale_revision,
            input,
            pricing_context,
            pricing,
        } = request;
        let input = normalize_context_input(input)?;
        let txn = self.db.begin().await?;
        let (observed, policy) =
            super::observe_authoring_policy(self.locales.as_ref(), &txn, tenant_id, cart_id)
                .await?;
        let cart = load_cart_for_update_in_tx(&txn, tenant_id, cart_id).await?;
        super::verify_channel_binding(&observed, &cart)?;
        if let Some(revision) = expected_default_locale_revision {
            let exact_default = policy.as_ref().is_some_and(|proof| {
                proof.configuration.revision == revision
                    && input
                        .locale_code
                        .as_deref()
                        .and_then(|tag| rustok_api::RuntimeLocale::new(tag).ok())
                        .as_ref()
                        == Some(&proof.configuration.policy.default_locale)
            });
            if !exact_default {
                txn.rollback().await?;
                return Err(CartError::PricingContextChanged);
            }
        }
        let (_, fallback) = super::authoring_locale(
            policy.as_ref(),
            tenant_id,
            cart.channel_id,
            cart.channel_slug.as_deref(),
            input.locale_code.as_deref(),
            false,
        )?;
        ensure_active(&cart.status, "update_context")?;
        pricing_context.verify_locked(&txn, &cart).await?;
        match pricing {
            CartContextPricing::Preserve => {
                ensure_preserved_price_basis(
                    &cart,
                    &input,
                    pricing_context.observed_line_count() > 0,
                )?;
            }
            CartContextPricing::Reprice(plan) => {
                let target = crate::pricing_context_guard::pricing_scope_from_model(&cart)
                    .with_input(&input);
                if plan.scope != target {
                    return Err(CartError::PricingContextChanged);
                }
                apply_pricing_updates(&txn, &cart, plan.updates, PricingCoverage::Complete).await?;
            }
        }
        let updated = apply_context_input(&txn, &cart, &input).await?;
        recalculate_totals(
            &txn,
            self.tax_calculation_port.as_ref(),
            self.shipping_option_read_port.as_ref(),
            &self.region_tax_policy,
            updated,
        )
        .await?;
        reconcile_cart_shipping_state(&txn, cart_id).await?;
        self.finish_with_response(txn, tenant_id, cart_id, Some(&fallback))
            .await
    }
}
