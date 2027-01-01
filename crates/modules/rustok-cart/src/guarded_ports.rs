use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use sea_orm::DatabaseConnection;

use crate::CartResponse;
use crate::guest_access::{
    attach_transient_guest_token, guest_cart_token_from_context, prepare_guest_cart_metadata,
    record_issued_guest_cart_token, sanitize_guest_cart_metadata, verify_guest_cart_token,
};
use crate::ports::{
    CartCheckoutLifecycleRequest, CartCheckoutPort, CartCheckoutSnapshotRequest,
    CartContextUpdateRequest, CartStorefrontAddLineItemRequest, CartStorefrontCreateRequest,
    CartStorefrontLineItemPricingRequest, CartStorefrontPort, CartStorefrontReadRequest,
    CartStorefrontRemoveLineItemRequest, CartStorefrontRepriceRequest,
};

pub fn guarded_cart_storefront_port(
    db: DatabaseConnection,
    locales: Option<crate::CartLocalePolicy>,
) -> Arc<dyn CartStorefrontPort> {
    guarded_cart_storefront_port_for(crate::CartService::new(db).with_locale_policy(locales))
}

pub(crate) fn guarded_cart_storefront_port_for(
    service: crate::CartService,
) -> Arc<dyn CartStorefrontPort> {
    Arc::new(GuardedCartPort::new(
        crate::owner_ports::owner_cart_storefront_port(service.clone()),
        crate::owner_ports::owner_cart_checkout_port(service),
    ))
}

pub fn guarded_cart_checkout_port(
    db: DatabaseConnection,
    locales: Option<crate::CartLocalePolicy>,
) -> Arc<dyn CartCheckoutPort> {
    guarded_cart_checkout_port_for(crate::CartService::new(db).with_locale_policy(locales))
}

pub(crate) fn guarded_cart_checkout_port_for(
    service: crate::CartService,
) -> Arc<dyn CartCheckoutPort> {
    Arc::new(GuardedCartPort::new(
        crate::owner_ports::owner_cart_storefront_port(service.clone()),
        crate::owner_ports::owner_cart_checkout_port(service),
    ))
}

struct GuardedCartPort {
    storefront: Arc<dyn CartStorefrontPort>,
    checkout: Arc<dyn CartCheckoutPort>,
}

impl GuardedCartPort {
    fn new(storefront: Arc<dyn CartStorefrontPort>, checkout: Arc<dyn CartCheckoutPort>) -> Self {
        Self {
            storefront,
            checkout,
        }
    }

    async fn authorize_cart(
        &self,
        context: &PortContext,
        cart_id: uuid::Uuid,
    ) -> Result<CartResponse, PortError> {
        if cart_id.is_nil() {
            return Err(PortError::validation(
                "cart.cart_id_nil",
                "cart_id must not be a nil UUID",
            ));
        }
        let cart = self
            .storefront
            .read_storefront_cart(context.clone(), CartStorefrontReadRequest { cart_id })
            .await?;
        authorize_guest_cart(context, &cart)?;
        Ok(cart)
    }
}

fn authorize_guest_cart(context: &PortContext, cart: &CartResponse) -> Result<(), PortError> {
    // Customer-owned carts are already protected by authenticated customer
    // ownership at the Store transport boundary and remain available to trusted
    // internal Service/System callers through this guarded port.
    //
    // Guest carts are different: their only persisted access capability is the
    // guest token hash. Actor kind alone must never grant access to them,
    // because an anonymous HTTP request is intentionally represented as a
    // service actor by the Store transport adapter.
    if cart.customer_id.is_some() {
        return Ok(());
    }

    let presented_token = guest_cart_token_from_context(context);
    if verify_guest_cart_token(&cart.metadata, presented_token.as_deref()) {
        Ok(())
    } else {
        Err(PortError::forbidden(
            "cart.guest_access_denied",
            "A valid guest cart access token is required",
        ))
    }
}

fn sanitize_cart(mut cart: CartResponse) -> CartResponse {
    cart.metadata = sanitize_guest_cart_metadata(cart.metadata);
    cart
}

#[async_trait]
impl CartStorefrontPort for GuardedCartPort {
    async fn read_storefront_cart(
        &self,
        context: PortContext,
        request: CartStorefrontReadRequest,
    ) -> Result<CartResponse, PortError> {
        if request.cart_id.is_nil() {
            return Err(PortError::validation(
                "cart.cart_id_nil",
                "cart_id must not be a nil UUID",
            ));
        }
        tracing::debug!(
            boundary = "guarded_cart_storefront_port",
            operation = "read_storefront_cart",
            tenant_id = %context.tenant_id,
            cart_id = %request.cart_id,
            "reading guarded storefront cart"
        );
        let cart = self
            .storefront
            .read_storefront_cart(context.clone(), request)
            .await?;
        authorize_guest_cart(&context, &cart)?;
        Ok(sanitize_cart(cart))
    }

    async fn create_storefront_cart(
        &self,
        context: PortContext,
        mut request: CartStorefrontCreateRequest,
    ) -> Result<CartResponse, PortError> {
        if matches!(request.channel_id, Some(id) if id.is_nil()) {
            return Err(PortError::validation(
                "cart.channel_id_nil",
                "channel_id must not be a nil UUID",
            ));
        }

        tracing::debug!(
            boundary = "guarded_cart_storefront_port",
            operation = "create_storefront_cart",
            tenant_id = %context.tenant_id,
            channel_id = ?request.channel_id,
            channel_slug = ?request.channel_slug,
            "creating guarded storefront cart"
        );
        let (metadata, token) = prepare_guest_cart_metadata(
            request.input.customer_id,
            std::mem::take(&mut request.input.metadata),
        );
        request.input.metadata = metadata;
        let mut cart = sanitize_cart(
            self.storefront
                .create_storefront_cart(context, request)
                .await?,
        );
        if let Some(token) = token {
            record_issued_guest_cart_token(&token);
            // Preserve compatibility for non-HTTP callers that receive the
            // newly created cart directly. The token is transient and was
            // never persisted; later reads sanitize all reserved fields.
            attach_transient_guest_token(&mut cart, token);
        }
        Ok(cart)
    }

    async fn add_storefront_line_item(
        &self,
        context: PortContext,
        mut request: CartStorefrontAddLineItemRequest,
    ) -> Result<CartResponse, PortError> {
        let authorized = self.authorize_cart(&context, request.cart_id).await?;
        request.pricing_context.bind_authorized_access(&authorized);
        self.storefront
            .add_storefront_line_item(context, request)
            .await
            .map(sanitize_cart)
    }

    async fn update_storefront_context(
        &self,
        context: PortContext,
        mut request: CartContextUpdateRequest,
    ) -> Result<CartResponse, PortError> {
        let authorized = self.authorize_cart(&context, request.cart_id).await?;
        request.pricing_context.bind_authorized_access(&authorized);
        self.storefront
            .update_storefront_context(context, request)
            .await
            .map(sanitize_cart)
    }

    async fn update_storefront_line_item_pricing(
        &self,
        context: PortContext,
        mut request: CartStorefrontLineItemPricingRequest,
    ) -> Result<CartResponse, PortError> {
        let authorized = self.authorize_cart(&context, request.cart_id).await?;
        request.pricing_context.bind_authorized_access(&authorized);
        self.storefront
            .update_storefront_line_item_pricing(context, request)
            .await
            .map(sanitize_cart)
    }

    async fn remove_storefront_line_item(
        &self,
        context: PortContext,
        mut request: CartStorefrontRemoveLineItemRequest,
    ) -> Result<CartResponse, PortError> {
        let authorized = self.authorize_cart(&context, request.cart_id).await?;
        request.pricing_context.bind_authorized_access(&authorized);
        self.storefront
            .remove_storefront_line_item(context, request)
            .await
            .map(sanitize_cart)
    }

    async fn reprice_storefront_line_items(
        &self,
        context: PortContext,
        mut request: CartStorefrontRepriceRequest,
    ) -> Result<CartResponse, PortError> {
        let authorized = self.authorize_cart(&context, request.cart_id).await?;
        request.pricing_context.bind_authorized_access(&authorized);
        self.storefront
            .reprice_storefront_line_items(context, request)
            .await
            .map(sanitize_cart)
    }
}

#[async_trait]
impl CartCheckoutPort for GuardedCartPort {
    async fn read_cart_checkout_snapshot(
        &self,
        context: PortContext,
        request: CartCheckoutSnapshotRequest,
    ) -> Result<CartResponse, PortError> {
        self.authorize_cart(&context, request.cart_id).await?;
        self.checkout
            .read_cart_checkout_snapshot(context, request)
            .await
            .map(sanitize_cart)
    }

    async fn update_cart_checkout_context(
        &self,
        context: PortContext,
        mut request: CartContextUpdateRequest,
    ) -> Result<CartResponse, PortError> {
        let authorized = self.authorize_cart(&context, request.cart_id).await?;
        request.pricing_context.bind_authorized_access(&authorized);
        self.checkout
            .update_cart_checkout_context(context, request)
            .await
            .map(sanitize_cart)
    }

    async fn begin_cart_checkout(
        &self,
        context: PortContext,
        request: CartCheckoutLifecycleRequest,
    ) -> Result<CartResponse, PortError> {
        self.authorize_cart(&context, request.cart_id).await?;
        self.checkout
            .begin_cart_checkout(context, request)
            .await
            .map(sanitize_cart)
    }

    async fn release_cart_checkout(
        &self,
        context: PortContext,
        request: CartCheckoutLifecycleRequest,
    ) -> Result<CartResponse, PortError> {
        self.authorize_cart(&context, request.cart_id).await?;
        self.checkout
            .release_cart_checkout(context, request)
            .await
            .map(sanitize_cart)
    }

    async fn complete_cart_checkout(
        &self,
        context: PortContext,
        request: CartCheckoutLifecycleRequest,
    ) -> Result<CartResponse, PortError> {
        self.authorize_cart(&context, request.cart_id).await?;
        self.checkout
            .complete_cart_checkout(context, request)
            .await
            .map(sanitize_cart)
    }
}

#[cfg(test)]
mod tests {
    use super::authorize_guest_cart;
    use crate::CartResponse;
    use crate::guest_access::{guest_cart_claim, prepare_guest_cart_metadata};
    use rust_decimal::Decimal;
    use rustok_api::{PortActor, PortContext};
    use serde_json::json;
    use uuid::Uuid;

    fn cart(metadata: serde_json::Value) -> CartResponse {
        let now = chrono::Utc::now();
        CartResponse {
            id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            channel_id: None,
            channel_slug: None,
            customer_id: None,
            email: None,
            region_id: None,
            country_code: None,
            locale_code: None,
            selected_shipping_option_id: None,
            status: "active".to_string(),
            currency_code: "USD".to_string(),
            subtotal_amount: Decimal::ZERO,
            adjustment_total: Decimal::ZERO,
            shipping_total: Decimal::ZERO,
            total_amount: Decimal::ZERO,
            tax_total: Decimal::ZERO,
            metadata,
            created_at: now,
            updated_at: now,
            completed_at: None,
            line_items: Vec::new(),
            adjustments: Vec::new(),
            tax_lines: Vec::new(),
            delivery_groups: Vec::new(),
        }
    }

    #[test]
    fn trusted_service_and_system_actors_still_require_guest_capability() {
        let (metadata, token) = prepare_guest_cart_metadata(None, json!({}));
        let token = token.expect("guest token");
        for actor in [PortActor::service("internal"), PortActor::system()] {
            let base = PortContext::new(Uuid::new_v4().to_string(), actor, "en", "request");

            assert!(
                authorize_guest_cart(&base, &cart(metadata.clone())).is_err(),
                "trusted actor kind must not bypass a guest cart capability"
            );
            assert!(
                authorize_guest_cart(
                    &base.with_claim(guest_cart_claim(&token).expect("claim")),
                    &cart(metadata.clone()),
                )
                .is_ok()
            );
        }
    }

    #[test]
    fn customer_owned_carts_remain_available_to_trusted_internal_actors() {
        let metadata = json!({});
        for actor in [PortActor::service("internal"), PortActor::system()] {
            let context = PortContext::new(Uuid::new_v4().to_string(), actor, "en", "request");
            let mut customer_cart = cart(metadata.clone());
            customer_cart.customer_id = Some(Uuid::new_v4());

            assert!(
                authorize_guest_cart(&context, &customer_cart).is_ok(),
                "trusted internal actor should retain access to customer-owned carts"
            );
        }
    }

    #[test]
    fn guest_cart_requires_matching_claim() {
        let (metadata, token) = prepare_guest_cart_metadata(None, json!({}));
        let token = token.expect("guest token");
        let base = PortContext::new(
            Uuid::new_v4().to_string(),
            PortActor::user("guest-user"),
            "en",
            "request",
        );

        assert!(authorize_guest_cart(&base, &cart(metadata.clone())).is_err());
        assert!(
            authorize_guest_cart(
                &base.with_claim(guest_cart_claim(&token).expect("claim")),
                &cart(metadata),
            )
            .is_ok()
        );
    }
}
