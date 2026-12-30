//! Cart-owned material-input fence for Pricing/Inventory observations made before the write lock.
//!
//! This is not a monotonic revision, authorization token, durable receipt or cross-owner hold.

use async_trait::async_trait;
use chrono::Utc;
use sea_orm::{ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};
use uuid::Uuid;

use crate::{
    CartError,
    entities::{cart, cart_line_item},
};

pub use rustok_cart_ports::{CartPricingContextGuard, CartPricingScope, MAX_PRICED_CART_LINES};
use rustok_cart_ports::{CartPricingRowSnapshot, PricingLineSnapshot, guest_access_fingerprint};

pub(crate) fn pricing_scope_from_model(cart: &cart::Model) -> CartPricingScope {
    CartPricingScope {
        currency_code: cart.currency_code.clone(),
        region_id: cart.region_id,
        channel_id: cart.channel_id,
        channel_slug: cart.channel_slug.clone(),
        locale_code: cart.locale_code.clone(),
        country_code: cart.country_code.clone(),
    }
}

fn row_from_model(cart: &cart::Model) -> CartPricingRowSnapshot {
    CartPricingRowSnapshot {
        id: cart.id,
        tenant_id: cart.tenant_id,
        currency_code: cart.currency_code.clone(),
        region_id: cart.region_id,
        channel_id: cart.channel_id,
        channel_slug: cart.channel_slug.clone(),
        locale_code: cart.locale_code.clone(),
        customer_id: cart.customer_id,
        country_code: cart.country_code.clone(),
        updated_at: cart.updated_at.with_timezone(&Utc),
        guest_access_fingerprint: guest_access_fingerprint(&cart.metadata),
    }
}

fn line_from_model(line: &cart_line_item::Model) -> PricingLineSnapshot {
    PricingLineSnapshot {
        id: line.id,
        cart_id: line.cart_id,
        product_id: line.product_id,
        variant_id: line.variant_id,
        quantity: line.quantity,
        fulfillment_requirement: line.fulfillment_requirement.clone(),
        shipping_profile_slug:
            crate::services::cart::helpers::normalize_optional_shipping_profile_slug(Some(
                &line.shipping_profile_slug,
            )),
        unit_price: line.unit_price,
        total_price: line.total_price,
        currency_code: line.currency_code.clone(),
        updated_at: line.updated_at.with_timezone(&Utc),
    }
}

#[async_trait]
pub(crate) trait CartPricingLockedProof {
    async fn verify_locked<C: ConnectionTrait>(
        &self,
        conn: &C,
        cart: &cart::Model,
    ) -> Result<(), CartError>;
    async fn verify_removal_locked<C: ConnectionTrait>(
        &self,
        conn: &C,
        cart: &cart::Model,
        line_id: Uuid,
    ) -> Result<(), CartError>;
}

#[async_trait]
impl CartPricingLockedProof for CartPricingContextGuard {
    /// The caller must already hold Cart's write lock; only Cart-owned rows are read.
    async fn verify_locked<C: ConnectionTrait>(
        &self,
        conn: &C,
        cart: &cart::Model,
    ) -> Result<(), CartError> {
        self.require_pricing_observation()?;
        self.verify_row(&row_from_model(cart))?;
        let lines = cart_line_item::Entity::find()
            .filter(cart_line_item::Column::CartId.eq(cart.id))
            .order_by_asc(cart_line_item::Column::Id)
            .limit((MAX_PRICED_CART_LINES + 1) as u64)
            .all(conn)
            .await?;
        self.verify_lines(&lines.iter().map(line_from_model).collect::<Vec<_>>())
            .map_err(Into::into)
    }
    async fn verify_removal_locked<C: ConnectionTrait>(
        &self,
        conn: &C,
        cart: &cart::Model,
        line_id: Uuid,
    ) -> Result<(), CartError> {
        self.require_removal_observation(line_id)?;
        self.verify_row(&row_from_model(cart))?;
        let line = cart_line_item::Entity::find_by_id(line_id)
            .filter(cart_line_item::Column::CartId.eq(cart.id))
            .one(conn)
            .await?
            .ok_or(CartError::CartLineItemNotFound(line_id))?;
        self.verify_lines(&[line_from_model(&line)])
            .map_err(Into::into)
    }
}
