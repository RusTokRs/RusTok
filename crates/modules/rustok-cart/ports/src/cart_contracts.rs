//! Cart-owned transport-neutral read/write contracts; host supplies the implementation.
use crate::{
    AddCartLineItemInput, CartLineItemPricingUpdate, CartPricingAdjustmentUpdate, CartResponse,
    CreateCartInput, UpdateCartContextInput,
};
use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Transport-neutral owner boundary for cart checkout snapshots and lifecycle.
#[async_trait]
pub trait CartCheckoutPort: Send + Sync {
    async fn read_cart_checkout_snapshot(
        &self,
        context: PortContext,
        request: CartCheckoutSnapshotRequest,
    ) -> Result<CartResponse, PortError>;

    async fn update_cart_checkout_context(
        &self,
        context: PortContext,
        request: CartContextUpdateRequest,
    ) -> Result<CartResponse, PortError>;

    async fn begin_cart_checkout(
        &self,
        context: PortContext,
        request: CartCheckoutLifecycleRequest,
    ) -> Result<CartResponse, PortError>;

    async fn release_cart_checkout(
        &self,
        context: PortContext,
        request: CartCheckoutLifecycleRequest,
    ) -> Result<CartResponse, PortError>;

    async fn complete_cart_checkout(
        &self,
        context: PortContext,
        request: CartCheckoutLifecycleRequest,
    ) -> Result<CartResponse, PortError>;
}

/// Transport-neutral owner boundary for storefront cart reads and mutations.
///
/// A host-selected provider must scope its operations to the caller's tenant, enforce
/// guest Cart capabilities, and preserve the Cart owner's guarded write semantics.
/// The transport checks customer ownership; a service actor is not a guest capability.
#[async_trait]
pub trait CartStorefrontPort: Send + Sync {
    async fn read_storefront_cart(
        &self,
        context: PortContext,
        request: CartStorefrontReadRequest,
    ) -> Result<CartResponse, PortError>;

    async fn create_storefront_cart(
        &self,
        context: PortContext,
        request: CartStorefrontCreateRequest,
    ) -> Result<CartResponse, PortError>;

    async fn add_storefront_line_item(
        &self,
        context: PortContext,
        request: CartStorefrontAddLineItemRequest,
    ) -> Result<CartResponse, PortError>;

    async fn update_storefront_context(
        &self,
        context: PortContext,
        request: CartContextUpdateRequest,
    ) -> Result<CartResponse, PortError>;

    async fn update_storefront_line_item_pricing(
        &self,
        context: PortContext,
        request: CartStorefrontLineItemPricingRequest,
    ) -> Result<CartResponse, PortError>;

    async fn remove_storefront_line_item(
        &self,
        context: PortContext,
        request: CartStorefrontRemoveLineItemRequest,
    ) -> Result<CartResponse, PortError>;

    async fn reprice_storefront_line_items(
        &self,
        context: PortContext,
        request: CartStorefrontRepriceRequest,
    ) -> Result<CartResponse, PortError>;
}

/// A storefront owner response must name the admitted tenant and Cart.
pub fn validate_cart_storefront_response(
    context: &PortContext,
    expected_cart_id: Option<Uuid>,
    cart: &CartResponse,
) -> Result<(), PortError> {
    let tenant_id = Uuid::parse_str(&context.tenant_id)
        .ok()
        .filter(|id| !id.is_nil());
    if tenant_id != Some(cart.tenant_id)
        || cart.id.is_nil()
        || expected_cart_id.is_some_and(|id| id.is_nil() || id != cart.id)
        || cart
            .line_items
            .iter()
            .any(|line| line.cart_id != cart.id || line.id.is_nil())
        || cart
            .adjustments
            .iter()
            .any(|adjustment| adjustment.cart_id != cart.id || adjustment.id.is_nil())
        || cart
            .tax_lines
            .iter()
            .any(|line| line.cart_id != cart.id || line.id.is_nil())
    {
        return Err(PortError::invariant_violation(
            "cart.storefront_response_mismatch",
            "Cart owner returned an unrelated projection",
        ));
    }
    Ok(())
}

/// Transport-neutral owner boundary for cart promotion preview and application.
#[async_trait]
pub trait CartPromotionPort: Send + Sync {
    async fn read_cart_promotion_preview(
        &self,
        context: PortContext,
        request: CartPromotionRequest,
    ) -> Result<crate::CartPromotionPreview, PortError>;

    async fn apply_cart_promotion(
        &self,
        context: PortContext,
        request: CartPromotionRequest,
    ) -> Result<CartResponse, PortError>;
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CartPromotionScopeRequest {
    Cart,
    LineItem,
    Shipping,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CartPromotionKindRequest {
    PercentageDiscount,
    FixedDiscount,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CartPromotionRequest {
    pub cart_id: Uuid,
    pub line_item_id: Option<Uuid>,
    pub scope: CartPromotionScopeRequest,
    pub kind: CartPromotionKindRequest,
    pub source_id: String,
    pub amount: rust_decimal::Decimal,
    pub metadata: serde_json::Value,
}

/// Bind a selected owner's preview to the exact request, before presenting it.
pub fn validate_cart_promotion_preview(
    tenant_id: Uuid,
    request: &CartPromotionRequest,
    preview: &crate::CartPromotionPreview,
) -> Result<(), PortError> {
    let kind_matches = matches!(
        (&request.kind, &preview.kind),
        (
            CartPromotionKindRequest::PercentageDiscount,
            crate::CartPromotionKind::PercentageDiscount
        ) | (
            CartPromotionKindRequest::FixedDiscount,
            crate::CartPromotionKind::FixedDiscount
        )
    );
    if tenant_id.is_nil()
        || request.cart_id.is_nil()
        || preview.tenant_id != tenant_id
        || preview.cart_id != request.cart_id
        || preview.scope != request.scope
        || preview.line_item_id != request.line_item_id
        || preview.source_id != request.source_id.trim()
        || preview.requested_amount != request.amount
        || !kind_matches
        || preview.currency_code.len() != 3
        || !preview
            .currency_code
            .bytes()
            .all(|b| b.is_ascii_alphabetic())
        || preview.base_amount < rust_decimal::Decimal::ZERO
        || preview.adjustment_amount < rust_decimal::Decimal::ZERO
        || preview.adjusted_amount < rust_decimal::Decimal::ZERO
        || preview.adjustment_amount > preview.base_amount
        || preview.adjusted_amount > preview.base_amount
    {
        return Err(PortError::invariant_violation(
            "cart.promotion_preview_mismatch",
            "Cart promotion preview does not match the request",
        ));
    }
    Ok(())
}

/// A selected command result cannot substitute a different tenant or Cart.
pub fn validate_cart_promotion_result(
    tenant_id: Uuid,
    request: &CartPromotionRequest,
    cart: &CartResponse,
) -> Result<(), PortError> {
    if tenant_id.is_nil()
        || request.cart_id.is_nil()
        || cart.tenant_id != tenant_id
        || cart.id != request.cart_id
    {
        return Err(PortError::invariant_violation(
            "cart.promotion_result_mismatch",
            "Cart promotion result does not match the request",
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CartStorefrontReadRequest {
    pub cart_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CartStorefrontCreateRequest {
    pub input: CreateCartInput,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CartStorefrontAddLineItemRequest {
    pub cart_id: Uuid,
    pub input: AddCartLineItemInput,
    pub pricing_adjustment: Option<CartPricingAdjustmentUpdate>,
    /// Context read by Commerce before obtaining the authoritative Pricing result.
    pub pricing_context: crate::CartPricingContextGuard,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CartContextUpdateRequest {
    pub cart_id: Uuid,
    /// Revision of the owner default observed before repricing a reset.
    pub expected_default_locale_revision: Option<i64>,
    pub input: UpdateCartContextInput,
    pub pricing_context: crate::CartPricingContextGuard,
    pub pricing: crate::CartContextPricing,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CartStorefrontLineItemPricingRequest {
    pub cart_id: Uuid,
    pub line_item_id: Uuid,
    pub quantity: i32,
    pub unit_price: rust_decimal::Decimal,
    pub pricing_adjustment: Option<CartPricingAdjustmentUpdate>,
    pub pricing_context: crate::CartPricingContextGuard,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CartStorefrontRemoveLineItemRequest {
    pub cart_id: Uuid,
    pub line_item_id: Uuid,
    pub pricing_context: crate::CartPricingContextGuard,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CartStorefrontRepriceRequest {
    pub cart_id: Uuid,
    pub updates: Vec<CartLineItemPricingUpdate>,
    pub pricing_context: crate::CartPricingContextGuard,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CartCheckoutSnapshotRequest {
    pub cart_id: Uuid,
    pub locale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CartCheckoutLifecycleRequest {
    pub cart_id: Uuid,
}

#[cfg(test)]
mod promotion_proof_tests {
    use super::*;
    use crate::{CartPromotionKind, CartPromotionPreview};
    use rust_decimal::Decimal;

    #[test]
    fn selected_promotion_preview_requires_exact_request_proof() {
        let tenant = Uuid::new_v4();
        let request = CartPromotionRequest {
            cart_id: Uuid::new_v4(),
            line_item_id: None,
            scope: CartPromotionScopeRequest::Shipping,
            kind: CartPromotionKindRequest::FixedDiscount,
            source_id: "shipping-promo".into(),
            amount: Decimal::ONE,
            metadata: serde_json::Value::Null,
        };
        let preview = CartPromotionPreview {
            tenant_id: tenant,
            cart_id: request.cart_id,
            scope: request.scope.clone(),
            source_id: request.source_id.clone(),
            requested_amount: request.amount,
            kind: CartPromotionKind::FixedDiscount,
            line_item_id: None,
            currency_code: "EUR".into(),
            base_amount: Decimal::from(2),
            adjustment_amount: Decimal::ONE,
            adjusted_amount: Decimal::ONE,
        };
        assert!(validate_cart_promotion_preview(tenant, &request, &preview).is_ok());
        let mut foreign = preview.clone();
        foreign.cart_id = Uuid::new_v4();
        assert!(validate_cart_promotion_preview(tenant, &request, &foreign).is_err());
        let mut foreign = preview.clone();
        foreign.tenant_id = Uuid::new_v4();
        assert!(validate_cart_promotion_preview(tenant, &request, &foreign).is_err());
        let mut foreign = preview.clone();
        foreign.scope = CartPromotionScopeRequest::Cart;
        assert!(validate_cart_promotion_preview(tenant, &request, &foreign).is_err());
        let mut foreign = preview.clone();
        foreign.requested_amount = Decimal::from(2);
        assert!(validate_cart_promotion_preview(tenant, &request, &foreign).is_err());
        let mut foreign = preview;
        foreign.source_id = "other".into();
        assert!(validate_cart_promotion_preview(tenant, &request, &foreign).is_err());
    }
}
