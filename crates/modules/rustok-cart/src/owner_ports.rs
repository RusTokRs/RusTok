use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError, PortErrorKind};
use rustok_cart_ports::{
    CART_CHECKOUT_IDENTITY_READ_CLAIM, CartCheckoutIdentity, CartCheckoutIdentityReadPort,
    ReadCartCheckoutIdentityRequest,
};
use rustok_cart_ports::{
    CART_CHECKOUT_TRANSACTION_CLAIM, CartCheckoutLineBinding, CartCheckoutLineBindingRequest,
    CartCheckoutSettlement, CartCheckoutTransactionNativePort, CartCheckoutTransactionPort,
    CartCheckoutTransactionRequest,
};
use sea_orm::{DatabaseConnection, DatabaseTransaction};
use uuid::Uuid;

use crate::ports::{
    CartCheckoutLifecycleRequest, CartCheckoutPort, CartCheckoutSnapshotRequest,
    CartContextUpdateRequest, CartStorefrontAddLineItemRequest, CartStorefrontCreateRequest,
    CartStorefrontLineItemPricingRequest, CartStorefrontPort, CartStorefrontReadRequest,
    CartStorefrontRemoveLineItemRequest, CartStorefrontRepriceRequest,
};
use crate::{CartError, CartResponse, CartService};

const READ_CART_CHECKOUT_SNAPSHOT_OPERATION: &str = "read_cart_checkout_snapshot";
const UPDATE_CART_CHECKOUT_CONTEXT_OPERATION: &str = "update_cart_checkout_context";
const BEGIN_CART_CHECKOUT_OPERATION: &str = "begin_cart_checkout";
const RELEASE_CART_CHECKOUT_OPERATION: &str = "release_cart_checkout";
const COMPLETE_CART_CHECKOUT_OPERATION: &str = "complete_cart_checkout";
const READ_STOREFRONT_CART_OPERATION: &str = "read_storefront_cart";
const CREATE_STOREFRONT_CART_OPERATION: &str = "create_storefront_cart";
const ADD_STOREFRONT_LINE_ITEM_OPERATION: &str = "add_storefront_line_item";
const UPDATE_STOREFRONT_CONTEXT_OPERATION: &str = "update_storefront_context";
const UPDATE_STOREFRONT_LINE_ITEM_PRICING_OPERATION: &str = "update_storefront_line_item_pricing";
const REMOVE_STOREFRONT_LINE_ITEM_OPERATION: &str = "remove_storefront_line_item";
const REPRICE_STOREFRONT_LINE_ITEMS_OPERATION: &str = "reprice_storefront_line_items";

pub fn in_process_cart_checkout_identity_read_port(
    db: DatabaseConnection,
) -> Arc<dyn CartCheckoutIdentityReadPort> {
    Arc::new(OwnerCartPort::new(db))
}

/// Select the native Cart participant. Every operation borrows the caller's transaction.
pub fn in_process_cart_checkout_transaction_port()
-> CartCheckoutTransactionNativePort<DatabaseTransaction> {
    Arc::new(NativeCartCheckoutTransaction)
}

struct NativeCartCheckoutTransaction;

fn require_checkout_transaction_context(
    context: &PortContext,
    operation: &'static str,
    policy: PortCallPolicy,
    request: CartCheckoutTransactionRequest,
) -> Result<Uuid, PortError> {
    require_cart_policy(context, operation, policy)?;
    if !matches!(
        context.actor.kind,
        PortActorKind::Service | PortActorKind::System
    ) || !context
        .claims
        .iter()
        .any(|claim| claim == CART_CHECKOUT_TRANSACTION_CLAIM)
    {
        return Err(PortError::forbidden(
            "cart.checkout_transaction_forbidden",
            "Cart checkout transaction requires an internal capability",
        ));
    }
    if request.checkout_operation_id.is_nil() || request.cart_id.is_nil() {
        return Err(PortError::validation(
            "cart.checkout_transaction_identity",
            "Cart checkout transaction requires exact identities",
        ));
    }
    parse_cart_tenant_id(context, operation)
}

#[async_trait]
impl CartCheckoutTransactionPort for NativeCartCheckoutTransaction {
    type Transaction = DatabaseTransaction;

    async fn read_checkout_line_in_tx(
        &self,
        txn: &DatabaseTransaction,
        context: &PortContext,
        request: CartCheckoutLineBindingRequest,
    ) -> Result<CartCheckoutLineBinding, PortError> {
        const OPERATION: &str = "read_checkout_line_in_tx";
        let tenant_id = require_checkout_transaction_context(
            context,
            OPERATION,
            PortCallPolicy::read(),
            request.checkout,
        )?;
        if request.line_item_id.is_nil() {
            return Err(PortError::validation(
                "cart.checkout_line_identity",
                "Cart line ID must not be nil",
            ));
        }
        let line = CartService::get_line_item_binding_in_tx(
            txn,
            tenant_id,
            request.checkout.cart_id,
            request.line_item_id,
        )
        .await
        .map_err(|error| cart_error_to_port_error(context, OPERATION, error))?
        .ok_or_else(|| {
            PortError::not_found("cart.line_item_not_found", "Cart line item was not found")
        })?;
        Ok(CartCheckoutLineBinding {
            tenant_id,
            checkout: request.checkout,
            line,
        })
    }

    async fn settle_failed_checkout_in_tx(
        &self,
        txn: &DatabaseTransaction,
        context: &PortContext,
        request: CartCheckoutTransactionRequest,
    ) -> Result<CartCheckoutSettlement, PortError> {
        const OPERATION: &str = "settle_failed_checkout_in_tx";
        let tenant_id = require_checkout_transaction_context(
            context,
            OPERATION,
            PortCallPolicy::write(),
            request,
        )?;
        let previous_status =
            CartService::settle_failed_checkout_in_tx(txn, tenant_id, request.cart_id)
                .await
                .map_err(|error| cart_error_to_port_error(context, OPERATION, error))?;
        let current_status = match previous_status {
            Some(rustok_cart_ports::CartStatus::CheckingOut) => {
                Some(rustok_cart_ports::CartStatus::Active)
            }
            status => status,
        };
        Ok(CartCheckoutSettlement {
            tenant_id,
            checkout: request,
            previous_status,
            current_status,
        })
    }
}

pub(crate) fn owner_cart_storefront_port(service: CartService) -> Arc<dyn CartStorefrontPort> {
    Arc::new(OwnerCartPort { service })
}

pub(crate) fn owner_cart_checkout_port(service: CartService) -> Arc<dyn CartCheckoutPort> {
    Arc::new(OwnerCartPort { service })
}

struct OwnerCartPort {
    service: CartService,
}

impl OwnerCartPort {
    fn new(db: DatabaseConnection) -> Self {
        Self {
            service: CartService::new(db),
        }
    }
}

#[async_trait]
impl CartCheckoutIdentityReadPort for OwnerCartPort {
    async fn read_cart_checkout_identity(
        &self,
        context: PortContext,
        request: ReadCartCheckoutIdentityRequest,
    ) -> Result<CartCheckoutIdentity, PortError> {
        const OPERATION: &str = "read_cart_checkout_identity";
        require_cart_policy(&context, OPERATION, PortCallPolicy::read())?;
        if !matches!(
            context.actor.kind,
            PortActorKind::Service | PortActorKind::System
        ) || !context
            .claims
            .iter()
            .any(|claim| claim == CART_CHECKOUT_IDENTITY_READ_CLAIM)
        {
            return Err(PortError::forbidden(
                "cart.checkout_identity_forbidden",
                "the caller is not authorized to read checkout cart identity",
            ));
        }
        let tenant_id = parse_cart_tenant_id(&context, OPERATION)?;
        self.service
            .read_checkout_identity(tenant_id, request.cart_id)
            .await
            .map_err(|error| cart_error_to_port_error(&context, OPERATION, error))
    }
}

#[async_trait]
impl CartCheckoutPort for OwnerCartPort {
    async fn read_cart_checkout_snapshot(
        &self,
        context: PortContext,
        request: CartCheckoutSnapshotRequest,
    ) -> Result<CartResponse, PortError> {
        let owner_operation = READ_CART_CHECKOUT_SNAPSHOT_OPERATION;
        require_cart_policy(&context, owner_operation, PortCallPolicy::read())?;
        let tenant_id = parse_cart_tenant_id(&context, owner_operation)?;
        if request.cart_id.is_nil() {
            return Err(PortError::validation(
                "cart.cart_id_nil",
                "cart_id must not be a nil UUID",
            ));
        }
        tracing::debug!(
            boundary = "owner_cart_port",
            operation = owner_operation,
            tenant_id = %tenant_id,
            cart_id = %request.cart_id,
            "reading cart checkout snapshot"
        );
        self.service
            .get_cart(tenant_id, request.cart_id)
            .await
            .map_err(|error| cart_error_to_port_error(&context, owner_operation, error))
    }

    async fn update_cart_checkout_context(
        &self,
        context: PortContext,
        request: CartContextUpdateRequest,
    ) -> Result<CartResponse, PortError> {
        let owner_operation = UPDATE_CART_CHECKOUT_CONTEXT_OPERATION;
        require_cart_policy(&context, owner_operation, PortCallPolicy::write())?;
        let tenant_id = parse_cart_tenant_id(&context, owner_operation)?;
        if request.cart_id.is_nil() {
            return Err(PortError::validation(
                "cart.cart_id_nil",
                "cart_id must not be a nil UUID",
            ));
        }
        tracing::debug!(
            boundary = "owner_cart_port",
            operation = owner_operation,
            tenant_id = %tenant_id,
            cart_id = %request.cart_id,
            "updating cart checkout context"
        );
        self.service
            .update_context(tenant_id, request)
            .await
            .map_err(|error| cart_error_to_port_error(&context, owner_operation, error))
    }

    async fn begin_cart_checkout(
        &self,
        context: PortContext,
        request: CartCheckoutLifecycleRequest,
    ) -> Result<CartResponse, PortError> {
        let owner_operation = BEGIN_CART_CHECKOUT_OPERATION;
        require_cart_policy(&context, owner_operation, PortCallPolicy::write())?;
        let tenant_id = parse_cart_tenant_id(&context, owner_operation)?;
        if request.cart_id.is_nil() {
            return Err(PortError::validation(
                "cart.cart_id_nil",
                "cart_id must not be a nil UUID",
            ));
        }
        tracing::debug!(
            boundary = "owner_cart_port",
            operation = owner_operation,
            tenant_id = %tenant_id,
            cart_id = %request.cart_id,
            "beginning cart checkout"
        );
        self.service
            .begin_checkout(tenant_id, request.cart_id)
            .await
            .map_err(|error| cart_error_to_port_error(&context, owner_operation, error))
    }

    async fn release_cart_checkout(
        &self,
        context: PortContext,
        request: CartCheckoutLifecycleRequest,
    ) -> Result<CartResponse, PortError> {
        let owner_operation = RELEASE_CART_CHECKOUT_OPERATION;
        require_cart_policy(&context, owner_operation, PortCallPolicy::write())?;
        let tenant_id = parse_cart_tenant_id(&context, owner_operation)?;
        if request.cart_id.is_nil() {
            return Err(PortError::validation(
                "cart.cart_id_nil",
                "cart_id must not be a nil UUID",
            ));
        }
        tracing::debug!(
            boundary = "owner_cart_port",
            operation = owner_operation,
            tenant_id = %tenant_id,
            cart_id = %request.cart_id,
            "releasing cart checkout"
        );
        self.service
            .release_checkout(tenant_id, request.cart_id)
            .await
            .map_err(|error| cart_error_to_port_error(&context, owner_operation, error))
    }

    async fn complete_cart_checkout(
        &self,
        context: PortContext,
        request: CartCheckoutLifecycleRequest,
    ) -> Result<CartResponse, PortError> {
        let owner_operation = COMPLETE_CART_CHECKOUT_OPERATION;
        require_cart_policy(&context, owner_operation, PortCallPolicy::write())?;
        let tenant_id = parse_cart_tenant_id(&context, owner_operation)?;
        if request.cart_id.is_nil() {
            return Err(PortError::validation(
                "cart.cart_id_nil",
                "cart_id must not be a nil UUID",
            ));
        }
        tracing::debug!(
            boundary = "owner_cart_port",
            operation = owner_operation,
            tenant_id = %tenant_id,
            cart_id = %request.cart_id,
            "completing cart checkout"
        );
        self.service
            .complete_cart(tenant_id, request.cart_id)
            .await
            .map_err(|error| cart_error_to_port_error(&context, owner_operation, error))
    }
}

#[async_trait]
impl CartStorefrontPort for OwnerCartPort {
    async fn read_storefront_cart(
        &self,
        context: PortContext,
        request: CartStorefrontReadRequest,
    ) -> Result<CartResponse, PortError> {
        let owner_operation = READ_STOREFRONT_CART_OPERATION;
        require_cart_policy(&context, owner_operation, PortCallPolicy::read())?;
        let tenant_id = parse_cart_tenant_id(&context, owner_operation)?;
        if request.cart_id.is_nil() {
            return Err(PortError::validation(
                "cart.cart_id_nil",
                "cart_id must not be a nil UUID",
            ));
        }
        tracing::debug!(
            boundary = "owner_cart_port",
            operation = owner_operation,
            tenant_id = %tenant_id,
            cart_id = %request.cart_id,
            "reading storefront cart"
        );
        self.service
            .get_cart(tenant_id, request.cart_id)
            .await
            .map_err(|error| cart_error_to_port_error(&context, owner_operation, error))
    }

    async fn create_storefront_cart(
        &self,
        context: PortContext,
        request: CartStorefrontCreateRequest,
    ) -> Result<CartResponse, PortError> {
        let owner_operation = CREATE_STOREFRONT_CART_OPERATION;
        require_cart_policy(&context, owner_operation, PortCallPolicy::write())?;
        let tenant_id = parse_cart_tenant_id(&context, owner_operation)?;
        if matches!(request.channel_id, Some(id) if id.is_nil()) {
            return Err(PortError::validation(
                "cart.channel_id_nil",
                "channel_id must not be a nil UUID",
            ));
        }

        tracing::debug!(
            boundary = "owner_cart_port",
            operation = owner_operation,
            tenant_id = %tenant_id,
            channel_id = ?request.channel_id,
            channel_slug = ?request.channel_slug,
            "creating storefront cart"
        );
        self.service
            .create_cart_with_channel(
                tenant_id,
                request.input,
                request.channel_id,
                request.channel_slug,
            )
            .await
            .map_err(|error| cart_error_to_port_error(&context, owner_operation, error))
    }

    async fn add_storefront_line_item(
        &self,
        context: PortContext,
        request: CartStorefrontAddLineItemRequest,
    ) -> Result<CartResponse, PortError> {
        let owner_operation = ADD_STOREFRONT_LINE_ITEM_OPERATION;
        require_cart_policy(&context, owner_operation, PortCallPolicy::write())?;
        let tenant_id = parse_cart_tenant_id(&context, owner_operation)?;
        if request.cart_id.is_nil() {
            return Err(PortError::validation(
                "cart.cart_id_nil",
                "cart_id must not be a nil UUID",
            ));
        }
        tracing::debug!(
            boundary = "owner_cart_port",
            operation = owner_operation,
            tenant_id = %tenant_id,
            cart_id = %request.cart_id,
            product_id = ?request.input.product_id,
            variant_id = ?request.input.variant_id,
            quantity = request.input.quantity,
            "adding storefront line item"
        );
        self.service
            .add_line_item_in_context(
                tenant_id,
                request.cart_id,
                request.input,
                request.pricing_adjustment,
                Some(request.pricing_context),
            )
            .await
            .map_err(|error| cart_error_to_port_error(&context, owner_operation, error))
    }

    async fn update_storefront_context(
        &self,
        context: PortContext,
        request: CartContextUpdateRequest,
    ) -> Result<CartResponse, PortError> {
        let owner_operation = UPDATE_STOREFRONT_CONTEXT_OPERATION;
        require_cart_policy(&context, owner_operation, PortCallPolicy::write())?;
        let tenant_id = parse_cart_tenant_id(&context, owner_operation)?;
        if request.cart_id.is_nil() {
            return Err(PortError::validation(
                "cart.cart_id_nil",
                "cart_id must not be a nil UUID",
            ));
        }
        if !matches!(&request.pricing, crate::CartContextPricing::Reprice(_)) {
            return Err(PortError::validation(
                "cart.context_pricing_required",
                "Buyer context changes require a complete target-context price plan",
            ));
        }
        tracing::debug!(
            boundary = "owner_cart_port",
            operation = owner_operation,
            tenant_id = %tenant_id,
            cart_id = %request.cart_id,
            "updating storefront context"
        );
        self.service
            .update_context(tenant_id, request)
            .await
            .map_err(|error| cart_error_to_port_error(&context, owner_operation, error))
    }

    async fn update_storefront_line_item_pricing(
        &self,
        context: PortContext,
        request: CartStorefrontLineItemPricingRequest,
    ) -> Result<CartResponse, PortError> {
        let owner_operation = UPDATE_STOREFRONT_LINE_ITEM_PRICING_OPERATION;
        require_cart_policy(&context, owner_operation, PortCallPolicy::write())?;
        let tenant_id = parse_cart_tenant_id(&context, owner_operation)?;
        if request.cart_id.is_nil() {
            return Err(PortError::validation(
                "cart.cart_id_nil",
                "cart_id must not be a nil UUID",
            ));
        }
        if request.line_item_id.is_nil() {
            return Err(PortError::validation(
                "cart.line_item_id_nil",
                "line_item_id must not be a nil UUID",
            ));
        }
        tracing::debug!(
            boundary = "owner_cart_port",
            operation = owner_operation,
            tenant_id = %tenant_id,
            cart_id = %request.cart_id,
            line_item_id = %request.line_item_id,
            quantity = request.quantity,
            unit_price = %request.unit_price,
            "updating storefront line item pricing"
        );
        self.service
            .update_line_item_pricing(
                tenant_id,
                request.cart_id,
                crate::CartLineItemPricingUpdate {
                    line_item_id: request.line_item_id,
                    quantity: request.quantity,
                    unit_price: request.unit_price,
                    pricing_adjustment: request.pricing_adjustment,
                },
                request.pricing_context,
            )
            .await
            .map_err(|error| cart_error_to_port_error(&context, owner_operation, error))
    }

    async fn remove_storefront_line_item(
        &self,
        context: PortContext,
        request: CartStorefrontRemoveLineItemRequest,
    ) -> Result<CartResponse, PortError> {
        let owner_operation = REMOVE_STOREFRONT_LINE_ITEM_OPERATION;
        require_cart_policy(&context, owner_operation, PortCallPolicy::write())?;
        let tenant_id = parse_cart_tenant_id(&context, owner_operation)?;
        if request.cart_id.is_nil() {
            return Err(PortError::validation(
                "cart.cart_id_nil",
                "cart_id must not be a nil UUID",
            ));
        }
        if request.line_item_id.is_nil() {
            return Err(PortError::validation(
                "cart.line_item_id_nil",
                "line_item_id must not be a nil UUID",
            ));
        }
        tracing::debug!(
            boundary = "owner_cart_port",
            operation = owner_operation,
            tenant_id = %tenant_id,
            cart_id = %request.cart_id,
            line_item_id = %request.line_item_id,
            "removing storefront line item"
        );
        self.service
            .remove_line_item(
                tenant_id,
                request.cart_id,
                request.line_item_id,
                request.pricing_context,
            )
            .await
            .map_err(|error| cart_error_to_port_error(&context, owner_operation, error))
    }

    async fn reprice_storefront_line_items(
        &self,
        context: PortContext,
        request: CartStorefrontRepriceRequest,
    ) -> Result<CartResponse, PortError> {
        let owner_operation = REPRICE_STOREFRONT_LINE_ITEMS_OPERATION;
        require_cart_policy(&context, owner_operation, PortCallPolicy::write())?;
        let tenant_id = parse_cart_tenant_id(&context, owner_operation)?;
        if request.cart_id.is_nil() {
            return Err(PortError::validation(
                "cart.cart_id_nil",
                "cart_id must not be a nil UUID",
            ));
        }
        for update in &request.updates {
            if update.line_item_id.is_nil() {
                return Err(PortError::validation(
                    "cart.line_item_id_nil",
                    "line_item_id must not be a nil UUID",
                ));
            }
        }
        tracing::debug!(
            boundary = "owner_cart_port",
            operation = owner_operation,
            tenant_id = %tenant_id,
            cart_id = %request.cart_id,
            updates_count = request.updates.len(),
            "repricing storefront line items"
        );
        self.service
            .reprice_line_items(
                tenant_id,
                request.cart_id,
                request.updates,
                request.pricing_context,
            )
            .await
            .map_err(|error| cart_error_to_port_error(&context, owner_operation, error))
    }
}

fn require_cart_policy(
    context: &PortContext,
    owner_operation: &'static str,
    policy: PortCallPolicy,
) -> Result<(), PortError> {
    context
        .require_policy(policy)
        .map_err(|error| cart_context_error(context, owner_operation, error))
}

fn parse_cart_tenant_id(
    context: &PortContext,
    owner_operation: &'static str,
) -> Result<Uuid, PortError> {
    let tenant_id = Uuid::parse_str(&context.tenant_id).map_err(|error| {
        tracing::warn!(
            error = ?error,
            internal_tenant_id = %context.tenant_id,
            correlation_id = %context.correlation_id,
            tenant_id = %context.tenant_id,
            operation = owner_operation,
            code = "cart.tenant_id_invalid",
            "cart owner tenant context is invalid"
        );
        PortError::validation("cart.tenant_id_invalid", "cart request context is invalid")
    })?;
    if tenant_id.is_nil() {
        tracing::warn!(
            internal_tenant_id = %context.tenant_id,
            correlation_id = %context.correlation_id,
            tenant_id = %context.tenant_id,
            operation = owner_operation,
            code = "cart.tenant_id_nil",
            "cart owner tenant context cannot be nil UUID"
        );
        return Err(PortError::validation(
            "cart.tenant_id_nil",
            "cart request context cannot have nil UUID tenant_id",
        ));
    }
    Ok(tenant_id)
}

fn cart_context_error(
    context: &PortContext,
    owner_operation: &'static str,
    error: PortError,
) -> PortError {
    tracing::warn!(
        internal_code = %error.code,
        internal_message = %error.message,
        kind = ?error.kind,
        retryable = error.retryable,
        correlation_id = %context.correlation_id,
        tenant_id = %context.tenant_id,
        operation = owner_operation,
        code = "cart.context_invalid",
        "cart owner call context was rejected"
    );

    let PortError {
        kind,
        code,
        retryable,
        ..
    } = error;
    match kind {
        PortErrorKind::Timeout => PortError::timeout(code, "cart request context is invalid"),
        PortErrorKind::Validation => PortError::validation(code, "cart request context is invalid"),
        kind => PortError::new(
            kind,
            "cart.context_invalid",
            "cart request context is invalid",
            retryable,
        ),
    }
}

fn cart_error_to_port_error(
    context: &PortContext,
    owner_operation: &'static str,
    error: CartError,
) -> PortError {
    let code = cart_error_code(&error);
    tracing::error!(
        error = ?error,
        correlation_id = %context.correlation_id,
        tenant_id = %context.tenant_id,
        operation = owner_operation,
        code,
        "cart owner operation failed"
    );

    match error {
        CartError::Validation(_) => {
            PortError::validation("cart.validation", "cart request is invalid")
        }
        CartError::CartNotFound(_) => {
            PortError::not_found("cart.cart_not_found", "cart was not found")
        }
        CartError::CartLineItemNotFound(_) => {
            PortError::not_found("cart.line_item_not_found", "cart line item was not found")
        }
        CartError::InvalidTransition { .. } => PortError::conflict(
            "cart.invalid_transition",
            "cart lifecycle transition conflicts with the current state",
        ),
        CartError::PricingContextChanged => PortError::conflict(
            "cart.pricing_context_changed",
            "Cart pricing context changed; refresh the cart and quote",
        ),
        CartError::Database(_) => PortError::unavailable(
            "cart.database_unavailable",
            "cart storage is temporarily unavailable",
        ),
        CartError::TaxBoundary {
            kind,
            code,
            retryable,
            ..
        }
        | CartError::ShippingBoundary {
            kind,
            code,
            retryable,
            ..
        } => PortError::new(kind, code, "cart boundary operation failed", retryable),
    }
}

fn cart_error_code(error: &CartError) -> &str {
    match error {
        CartError::Validation(_) => "cart.validation",
        CartError::CartNotFound(_) => "cart.cart_not_found",
        CartError::CartLineItemNotFound(_) => "cart.line_item_not_found",
        CartError::InvalidTransition { .. } => "cart.invalid_transition",
        CartError::PricingContextChanged => "cart.pricing_context_changed",
        CartError::Database(_) => "cart.database_unavailable",
        CartError::TaxBoundary { code, .. } | CartError::ShippingBoundary { code, .. } => {
            code.as_str()
        }
    }
}

#[cfg(test)]
mod admission_tests {
    use super::*;
    use rustok_api::PortActor;

    #[tokio::test]
    async fn validate_non_nil_uuid_rejects_nil_at_guarded_checkout_boundary() {
        let tenant = Uuid::new_v4();
        let context = PortContext::new(tenant.to_string(), PortActor::system(), "en", "req-1")
            .with_deadline(std::time::Duration::from_secs(1));
        let port = crate::in_process_cart_checkout_port(DatabaseConnection::default(), None);
        let err = port
            .read_cart_checkout_snapshot(
                context,
                CartCheckoutSnapshotRequest {
                    cart_id: Uuid::nil(),
                    locale: None,
                },
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "cart.cart_id_nil");
        assert!(err.message.contains("cart_id must not be a nil UUID"));
    }

    #[test]
    fn owner_port_tenant_parser_validates_nil_and_malformed() {
        let context = |tenant: String| PortContext::new(tenant, PortActor::system(), "en", "req-1");
        assert_eq!(
            parse_cart_tenant_id(&context(Uuid::nil().to_string()), "test")
                .unwrap_err()
                .code,
            "cart.tenant_id_nil"
        );
        assert_eq!(
            parse_cart_tenant_id(&context("not-a-uuid".into()), "test")
                .unwrap_err()
                .code,
            "cart.tenant_id_invalid"
        );
        let tenant = Uuid::new_v4();
        assert_eq!(
            parse_cart_tenant_id(&context(tenant.to_string()), "test").unwrap(),
            tenant
        );
    }
}
