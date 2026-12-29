use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{PLATFORM_FALLBACK_LOCALE, PortActor, PortContext, PortError, PortErrorKind};
use rustok_cart_ports::{CartCheckoutIdentityReadPort, MarketplaceCartSnapshotReadPort};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::atomic_checkout_port::{self as native, AtomicCartCheckoutPricingResolver};
use crate::checkout_snapshot::{PrepareCartCheckoutSnapshotRequest, PreparedCartCheckoutSnapshot};
use crate::{
    CartCheckoutLifecycleRequest, CartCheckoutPort, CartCheckoutSnapshotRequest,
    CartContextUpdateRequest, CartResponse, CartStorefrontReadRequest, UpdateCartContextInput,
    in_process_cart_checkout_identity_read_port, in_process_marketplace_cart_snapshot_read_port,
};

const READ_ATOMIC_CART_CHECKOUT_SNAPSHOT_OPERATION: &str = "read_atomic_cart_checkout_snapshot";
const UPDATE_ATOMIC_CART_CHECKOUT_CONTEXT_OPERATION: &str = "update_atomic_cart_checkout_context";
const BEGIN_ATOMIC_CART_CHECKOUT_OPERATION: &str = "begin_atomic_cart_checkout";
const RELEASE_ATOMIC_CART_CHECKOUT_OPERATION: &str = "release_atomic_cart_checkout";
const COMPLETE_ATOMIC_CART_CHECKOUT_OPERATION: &str = "complete_atomic_cart_checkout";
const PREPARE_ATOMIC_CART_CHECKOUT_OPERATION: &str = "prepare_atomic_cart_checkout";

struct GuardedAtomicCartCheckoutPort {
    inner: Arc<dyn CartCheckoutPort>,
}

#[derive(Clone)]
pub struct AtomicCartCheckoutHandle {
    inner: native::AtomicCartCheckoutHandle,
}

pub struct AtomicCartCheckoutBinding {
    pub port: Arc<dyn CartCheckoutPort>,
    pub handle: AtomicCartCheckoutHandle,
}

impl AtomicCartCheckoutHandle {
    pub fn shipping_runtime(&self) -> crate::CartShippingRuntime {
        crate::CartShippingRuntime::new(self.inner.service().shipping_reader())
            .with_region_tax_policy(self.inner.service().selected_region_tax_policy())
            .with_tax_calculation_port(self.inner.service().selected_tax_calculation_port())
    }

    pub fn cart_id(&self) -> Uuid {
        self.inner.cart_id()
    }

    pub async fn prepare(
        &self,
        tenant_id: Uuid,
        allow_existing_lock: bool,
    ) -> Result<PreparedCartCheckoutSnapshot, PortError> {
        let cart_id = self.cart_id();
        if tenant_id.is_nil() {
            return Err(PortError::validation(
                "cart.tenant_id_nil",
                "tenant_id must not be a nil UUID",
            ));
        }
        if cart_id.is_nil() {
            return Err(PortError::validation(
                "cart.cart_id_nil",
                "cart_id must not be a nil UUID",
            ));
        }
        tracing::debug!(
            boundary = "atomic_cart_checkout_handle",
            operation = PREPARE_ATOMIC_CART_CHECKOUT_OPERATION,
            tenant_id_non_nil = !tenant_id.is_nil(),
            cart_id = %cart_id,
            allow_existing_lock,
            "preparing atomic cart checkout handle"
        );
        let context = atomic_handle_context(tenant_id, cart_id);
        self.inner
            .prepare(tenant_id, allow_existing_lock)
            .await
            .map_err(|error| {
                map_atomic_checkout_error(&context, PREPARE_ATOMIC_CART_CHECKOUT_OPERATION, error)
            })
    }

    pub async fn read_snapshot(
        &self,
        tenant_id: Uuid,
    ) -> Result<PreparedCartCheckoutSnapshot, PortError> {
        let cart_id = self.cart_id();
        if tenant_id.is_nil() {
            return Err(PortError::validation(
                "cart.tenant_id_nil",
                "tenant_id must not be a nil UUID",
            ));
        }
        if cart_id.is_nil() {
            return Err(PortError::validation(
                "cart.cart_id_nil",
                "cart_id must not be a nil UUID",
            ));
        }
        tracing::debug!(
            boundary = "atomic_cart_checkout_handle",
            operation = READ_ATOMIC_CART_CHECKOUT_SNAPSHOT_OPERATION,
            tenant_id_non_nil = !tenant_id.is_nil(),
            cart_id = %cart_id,
            "reading atomic cart checkout handle snapshot"
        );
        let context = atomic_handle_context(tenant_id, cart_id);
        self.inner.read_snapshot(tenant_id).await.map_err(|error| {
            map_atomic_checkout_error(
                &context,
                READ_ATOMIC_CART_CHECKOUT_SNAPSHOT_OPERATION,
                error,
            )
        })
    }
}

pub fn bind_in_process_atomic_cart_checkout(
    db: DatabaseConnection,
    prepare_request: PrepareCartCheckoutSnapshotRequest,
) -> AtomicCartCheckoutBinding {
    wrap_binding(native::bind_in_process_atomic_cart_checkout(
        db,
        prepare_request,
    ))
}

pub(crate) fn bind_atomic_cart_checkout_for(
    service: crate::CartService,
    request: PrepareCartCheckoutSnapshotRequest,
) -> AtomicCartCheckoutBinding {
    wrap_binding(native::bind_atomic_cart_checkout(service, request, None))
}

/// An admitted storefront Cart and its owner. Its atomic checkout and recovery
/// must use this same storage, not a separately selected storefront provider.
pub struct AdmittedStorefrontCheckoutCart {
    db: DatabaseConnection,
    shipping: crate::CartShippingRuntime,
    cart: CartResponse,
}

pub struct StorefrontCheckoutCartBinding {
    pub atomic: AtomicCartCheckoutBinding,
    pub identity_read_port: Arc<dyn CartCheckoutIdentityReadPort>,
    pub marketplace_snapshot_read_port: Arc<dyn MarketplaceCartSnapshotReadPort>,
}

pub async fn admit_in_process_storefront_checkout_cart(
    db: DatabaseConnection,
    context: PortContext,
    cart_id: Uuid,
) -> Result<AdmittedStorefrontCheckoutCart, PortError> {
    admit_storefront_checkout_cart_with_shipping(
        crate::CartShippingRuntime::default(),
        db,
        context,
        cart_id,
    )
    .await
}

pub(crate) async fn admit_storefront_checkout_cart_with_shipping(
    shipping: crate::CartShippingRuntime,
    db: DatabaseConnection,
    context: PortContext,
    cart_id: Uuid,
) -> Result<AdmittedStorefrontCheckoutCart, PortError> {
    let cart = shipping
        .storefront_port(db.clone())
        .read_storefront_cart(context, CartStorefrontReadRequest { cart_id })
        .await?;
    Ok(AdmittedStorefrontCheckoutCart { db, shipping, cart })
}

impl AdmittedStorefrontCheckoutCart {
    pub fn cart(&self) -> &CartResponse {
        &self.cart
    }

    pub fn bind_atomic_checkout(
        self,
        input: UpdateCartContextInput,
        pricing_resolver: Arc<dyn AtomicCartCheckoutPricingResolver>,
    ) -> StorefrontCheckoutCartBinding {
        let Self { db, shipping, cart } = self;
        let atomic = wrap_binding(native::bind_in_process_atomic_cart_checkout_with_pricing(
            shipping.cart_service(db.clone()),
            PrepareCartCheckoutSnapshotRequest {
                cart_id: cart.id,
                input,
            },
            pricing_resolver,
        ));
        StorefrontCheckoutCartBinding {
            atomic,
            identity_read_port: in_process_cart_checkout_identity_read_port(db.clone()),
            marketplace_snapshot_read_port: in_process_marketplace_cart_snapshot_read_port(db),
        }
    }
}

pub fn in_process_atomic_cart_checkout_port(
    db: DatabaseConnection,
    prepare_request: PrepareCartCheckoutSnapshotRequest,
) -> Arc<dyn CartCheckoutPort> {
    bind_in_process_atomic_cart_checkout(db, prepare_request).port
}

fn wrap_binding(binding: native::AtomicCartCheckoutBinding) -> AtomicCartCheckoutBinding {
    AtomicCartCheckoutBinding {
        port: Arc::new(GuardedAtomicCartCheckoutPort {
            inner: binding.port,
        }),
        handle: AtomicCartCheckoutHandle {
            inner: binding.handle,
        },
    }
}

#[async_trait]
impl CartCheckoutPort for GuardedAtomicCartCheckoutPort {
    async fn read_cart_checkout_snapshot(
        &self,
        context: PortContext,
        request: CartCheckoutSnapshotRequest,
    ) -> Result<CartResponse, PortError> {
        if request.cart_id.is_nil() {
            return Err(PortError::validation(
                "cart.cart_id_nil",
                "cart_id must not be a nil UUID",
            ));
        }
        tracing::debug!(
            boundary = "guarded_atomic_cart_checkout_port",
            operation = READ_ATOMIC_CART_CHECKOUT_SNAPSHOT_OPERATION,
            tenant_id_length = context.tenant_id.len(),
            cart_id = %request.cart_id,
            "reading atomic cart checkout snapshot"
        );
        let error_context = context.clone();
        self.inner
            .read_cart_checkout_snapshot(context, request)
            .await
            .map_err(|error| {
                map_atomic_checkout_error(
                    &error_context,
                    READ_ATOMIC_CART_CHECKOUT_SNAPSHOT_OPERATION,
                    error,
                )
            })
    }

    async fn update_cart_checkout_context(
        &self,
        context: PortContext,
        request: CartContextUpdateRequest,
    ) -> Result<CartResponse, PortError> {
        if request.cart_id.is_nil() {
            return Err(PortError::validation(
                "cart.cart_id_nil",
                "cart_id must not be a nil UUID",
            ));
        }
        tracing::debug!(
            boundary = "guarded_atomic_cart_checkout_port",
            operation = UPDATE_ATOMIC_CART_CHECKOUT_CONTEXT_OPERATION,
            tenant_id_length = context.tenant_id.len(),
            cart_id = %request.cart_id,
            "updating atomic cart checkout context"
        );
        let error_context = context.clone();
        self.inner
            .update_cart_checkout_context(context, request)
            .await
            .map_err(|error| {
                map_atomic_checkout_error(
                    &error_context,
                    UPDATE_ATOMIC_CART_CHECKOUT_CONTEXT_OPERATION,
                    error,
                )
            })
    }

    async fn begin_cart_checkout(
        &self,
        context: PortContext,
        request: CartCheckoutLifecycleRequest,
    ) -> Result<CartResponse, PortError> {
        if request.cart_id.is_nil() {
            return Err(PortError::validation(
                "cart.cart_id_nil",
                "cart_id must not be a nil UUID",
            ));
        }
        tracing::debug!(
            boundary = "guarded_atomic_cart_checkout_port",
            operation = BEGIN_ATOMIC_CART_CHECKOUT_OPERATION,
            tenant_id_length = context.tenant_id.len(),
            cart_id = %request.cart_id,
            "beginning atomic cart checkout"
        );
        let error_context = context.clone();
        self.inner
            .begin_cart_checkout(context, request)
            .await
            .map_err(|error| {
                map_atomic_checkout_error(
                    &error_context,
                    BEGIN_ATOMIC_CART_CHECKOUT_OPERATION,
                    error,
                )
            })
    }

    async fn release_cart_checkout(
        &self,
        context: PortContext,
        request: CartCheckoutLifecycleRequest,
    ) -> Result<CartResponse, PortError> {
        if request.cart_id.is_nil() {
            return Err(PortError::validation(
                "cart.cart_id_nil",
                "cart_id must not be a nil UUID",
            ));
        }
        tracing::debug!(
            boundary = "guarded_atomic_cart_checkout_port",
            operation = RELEASE_ATOMIC_CART_CHECKOUT_OPERATION,
            tenant_id_length = context.tenant_id.len(),
            cart_id = %request.cart_id,
            "releasing atomic cart checkout"
        );
        let error_context = context.clone();
        self.inner
            .release_cart_checkout(context, request)
            .await
            .map_err(|error| {
                map_atomic_checkout_error(
                    &error_context,
                    RELEASE_ATOMIC_CART_CHECKOUT_OPERATION,
                    error,
                )
            })
    }

    async fn complete_cart_checkout(
        &self,
        context: PortContext,
        request: CartCheckoutLifecycleRequest,
    ) -> Result<CartResponse, PortError> {
        if request.cart_id.is_nil() {
            return Err(PortError::validation(
                "cart.cart_id_nil",
                "cart_id must not be a nil UUID",
            ));
        }
        tracing::debug!(
            boundary = "guarded_atomic_cart_checkout_port",
            operation = COMPLETE_ATOMIC_CART_CHECKOUT_OPERATION,
            tenant_id_length = context.tenant_id.len(),
            cart_id = %request.cart_id,
            "completing atomic cart checkout"
        );
        let error_context = context.clone();
        self.inner
            .complete_cart_checkout(context, request)
            .await
            .map_err(|error| {
                map_atomic_checkout_error(
                    &error_context,
                    COMPLETE_ATOMIC_CART_CHECKOUT_OPERATION,
                    error,
                )
            })
    }
}

fn atomic_handle_context(tenant_id: Uuid, cart_id: Uuid) -> PortContext {
    let key = format!("cart:{cart_id}:atomic-checkout-handle");
    PortContext::new(
        tenant_id.to_string(),
        PortActor::service("rustok-cart.atomic-checkout-guard"),
        PLATFORM_FALLBACK_LOCALE,
        key.clone(),
    )
    .with_idempotency_key(key)
}

fn map_atomic_checkout_error(
    context: &PortContext,
    owner_operation: &'static str,
    error: PortError,
) -> PortError {
    let technical = matches!(
        error.kind,
        PortErrorKind::Unavailable | PortErrorKind::Timeout | PortErrorKind::InvariantViolation
    );
    if technical {
        tracing::error!(
            correlation_id_length = context.correlation_id.len(),
            tenant_id_length = context.tenant_id.len(),
            operation = owner_operation,
            owner_code_length = error.code.len(),
            owner_message_length = error.message.len(),
            owner_kind = ?error.kind,
            retryable = error.retryable,
            "atomic cart checkout owner operation failed"
        );
    } else {
        tracing::warn!(
            correlation_id_length = context.correlation_id.len(),
            tenant_id_length = context.tenant_id.len(),
            operation = owner_operation,
            owner_code_length = error.code.len(),
            owner_message_length = error.message.len(),
            owner_kind = ?error.kind,
            retryable = error.retryable,
            "atomic cart checkout owner operation rejected"
        );
    }

    let PortError {
        kind,
        code,
        retryable,
        ..
    } = error;

    let public_message = match code.as_str() {
        "cart.checkout_pricing_changed" => {
            "cart checkout pricing changed; retry with a fresh cart snapshot"
        }
        "cart.checkout_adapter_cart_mismatch" => {
            "cart checkout adapter does not match the requested cart"
        }
        "cart.invalid_tenant_id" => "cart checkout request context is invalid",
        "cart.checkout_not_locked" => "cart checkout could not acquire the required cart lock",
        "cart.checkout_prepared_state_poisoned" => "cart checkout prepared state is unavailable",
        "cart.checkout_validation" => "cart checkout request is invalid",
        "cart.not_found" => "cart was not found",
        "cart.line_item_not_found" => "cart line item was not found",
        "cart.invalid_transition" => "cart lifecycle transition conflicts with the current state",
        "cart.checkout_storage_unavailable" => "cart checkout storage is temporarily unavailable",
        _ => match &kind {
            PortErrorKind::Validation => "cart checkout request is invalid",
            PortErrorKind::NotFound => "cart checkout resource was not found",
            PortErrorKind::Conflict => "cart checkout conflicts with the current state",
            PortErrorKind::Unavailable | PortErrorKind::Timeout => {
                "cart checkout is temporarily unavailable"
            }
            _ => "cart checkout operation could not be completed safely",
        },
    };

    PortError::new(kind, code, public_message, retryable)
}
