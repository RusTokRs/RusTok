use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError, PortErrorKind};
use rustok_cart_ports::{
    CART_CHECKOUT_IDENTITY_READ_CLAIM, CartCheckoutIdentity, CartCheckoutIdentityReadPort,
    ReadCartCheckoutIdentityRequest,
};
use sea_orm::DatabaseConnection;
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
