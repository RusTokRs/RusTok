use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{CartLineItemBindingSnapshot, CartStatus};

/// Internal capability for the caller-owned checkout transaction.
pub const CART_CHECKOUT_TRANSACTION_CLAIM: &str = "cart.checkout.transaction";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CartCheckoutTransactionRequest {
    pub checkout_operation_id: Uuid,
    pub cart_id: Uuid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CartCheckoutLineBindingRequest {
    pub checkout: CartCheckoutTransactionRequest,
    pub line_item_id: Uuid,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CartCheckoutLineBinding {
    pub tenant_id: Uuid,
    pub checkout: CartCheckoutTransactionRequest,
    pub line: CartLineItemBindingSnapshot,
}

impl CartCheckoutLineBinding {
    pub fn validate(
        &self,
        tenant: Uuid,
        request: CartCheckoutLineBindingRequest,
        variant: Uuid,
        quantity: i32,
    ) -> Result<(), PortError> {
        if self.tenant_id != tenant
            || self.checkout != request.checkout
            || self.line.cart_id != request.checkout.cart_id
            || self.line.id != request.line_item_id
            || self.line.variant_id != Some(variant)
            || self.line.quantity != quantity
            || quantity <= 0
            || variant.is_nil()
        {
            return Err(PortError::invariant_violation(
                "cart.checkout_line_binding_mismatch",
                "Cart line does not match the checkout reservation intent",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CartCheckoutSettlement {
    pub tenant_id: Uuid,
    pub checkout: CartCheckoutTransactionRequest,
    pub previous_status: Option<CartStatus>,
    pub current_status: Option<CartStatus>,
}

impl CartCheckoutSettlement {
    pub fn validate(
        &self,
        tenant: Uuid,
        request: CartCheckoutTransactionRequest,
    ) -> Result<(), PortError> {
        let expected = match self.previous_status {
            Some(CartStatus::CheckingOut) => Some(CartStatus::Active),
            status => status,
        };
        if self.tenant_id != tenant || self.checkout != request || self.current_status != expected {
            return Err(PortError::invariant_violation(
                "cart.checkout_settlement_mismatch",
                "Cart settlement does not match the admitted checkout",
            ));
        }
        Ok(())
    }
}

/// Native participant only. The caller owns the same transaction and its checkout
/// lease/CAS; no independent commit, RPC, or synthetic receipt may implement this.
#[async_trait]
pub trait CartCheckoutTransactionPort: Send + Sync {
    type Transaction: Sync;

    async fn read_checkout_line_in_tx(
        &self,
        txn: &Self::Transaction,
        context: &PortContext,
        request: CartCheckoutLineBindingRequest,
    ) -> Result<CartCheckoutLineBinding, PortError>;

    async fn settle_failed_checkout_in_tx(
        &self,
        txn: &Self::Transaction,
        context: &PortContext,
        request: CartCheckoutTransactionRequest,
    ) -> Result<CartCheckoutSettlement, PortError>;
}

pub type CartCheckoutTransactionNativePort<T> =
    Arc<dyn CartCheckoutTransactionPort<Transaction = T>>;
