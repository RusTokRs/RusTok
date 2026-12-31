use rustok_api::{
    AuthContext, OptionalAuthContext, PortActor, PortContext, PortError, PortErrorKind,
    RequestContext, TenantContext,
};
use rustok_cart_ports::UpdateCartContextInput;
use std::{sync::Arc, time::Duration};
use thiserror::Error;
use uuid::Uuid;

use crate::storefront_checkout_runtime::{
    StorefrontCheckoutCompletionCommand, StorefrontCheckoutRuntime,
};

const STOREFRONT_STAGED_CHECKOUT_OWNER: &str = "rustok_commerce.recovering_staged_checkout";
const STOREFRONT_STAGED_CHECKOUT_CART_OWNER: &str = "rustok_cart";
const STOREFRONT_STAGED_CHECKOUT_CUSTOMER_OWNER: &str = "rustok_customer";
const STOREFRONT_STAGED_CHECKOUT_BOUNDARY: &str = "commerce_storefront_staged_checkout_runtime";

#[derive(Debug, Error)]
pub enum StorefrontStagedCheckoutRuntimeError {
    #[error("checkout request is invalid")]
    Validation(String),
    #[error("checkout cart is not accessible")]
    CartAccess,
    #[error("authentication required for customer-owned cart")]
    AuthenticationRequired,
    #[error("checkout dependency is temporarily unavailable")]
    TemporarilyUnavailable,
    #[error("checkout could not be completed")]
    CheckoutFailed,
    #[error("checkout compensation is pending")]
    CompensationPending,
    #[error("checkout requires reconciliation")]
    ReconciliationRequired,
}

impl StorefrontStagedCheckoutRuntimeError {
    pub const fn public_code(&self) -> &'static str {
        match self {
            Self::Validation(_) => "checkout_operation_invalid",
            Self::CartAccess => "checkout_cart_not_accessible",
            Self::AuthenticationRequired => "checkout_authentication_required",
            Self::TemporarilyUnavailable => "checkout_temporarily_unavailable",
            Self::CheckoutFailed => "checkout_failed",
            Self::CompensationPending => "checkout_compensation_pending",
            Self::ReconciliationRequired => "checkout_reconciliation_required",
        }
    }

    pub const fn public_message(&self) -> &'static str {
        match self {
            Self::Validation(_) => "Checkout request is invalid",
            Self::CartAccess => "Checkout cart was not found or is not accessible",
            Self::AuthenticationRequired => "Authentication is required for customer-owned carts",
            Self::TemporarilyUnavailable => "Checkout is temporarily unavailable",
            Self::CheckoutFailed => "Checkout could not be completed",
            Self::CompensationPending => "Checkout failed and compensation will be retried",
            Self::ReconciliationRequired => {
                "Checkout requires reconciliation before it can continue"
            }
        }
    }

    pub const fn retryable(&self) -> bool {
        matches!(
            self,
            Self::TemporarilyUnavailable | Self::CompensationPending
        )
    }
}

/// Storefront command wrapper using the Product provider selected once on the runtime.
pub async fn complete_storefront_checkout(
    runtime: &StorefrontCheckoutRuntime,
    tenant: &TenantContext,
    request_context: &RequestContext,
    auth: OptionalAuthContext,
    idempotency_key: impl Into<String>,
    command: StorefrontCheckoutCompletionCommand,
) -> Result<crate::dto::CompleteCheckoutResponse, StorefrontStagedCheckoutRuntimeError> {
    complete_storefront_checkout_input(
        runtime,
        tenant.id,
        request_context,
        auth.0,
        idempotency_key,
        crate::dto::CompleteCheckoutInput {
            cart_id: command.cart_id,
            shipping_option_id: None,
            shipping_selections: None,
            region_id: None,
            country_code: None,
            locale: Some(request_context.locale.clone()),
            create_fulfillment: command.create_fulfillment,
            metadata: command.metadata,
        },
    )
    .await
}

/// Completes checkout using the selected public Product read capability.
///
/// Callers supply Product and Pricing through StorefrontCheckoutRuntime. An embedded host
/// may explicitly compose local owner adapters. A missing Pricing port blocks fresh quotes,
/// not replay of a completed checkout. Missing Product or Inventory likewise permits only
/// the existing completed-checkout recovery path.
pub async fn complete_storefront_checkout_input(
    runtime: &StorefrontCheckoutRuntime,
    tenant_id: Uuid,
    request_context: &RequestContext,
    auth: Option<AuthContext>,
    idempotency_key: impl Into<String>,
    mut checkout_input: crate::dto::CompleteCheckoutInput,
) -> Result<crate::dto::CompleteCheckoutResponse, StorefrontStagedCheckoutRuntimeError> {
    let idempotency_key = idempotency_key.into().trim().to_string();
    if idempotency_key.is_empty() || idempotency_key.len() > 191 {
        return Err(StorefrontStagedCheckoutRuntimeError::Validation(
            "idempotency key must contain 1 to 191 bytes".to_string(),
        ));
    }
    if checkout_input.cart_id.is_nil() {
        return Err(StorefrontStagedCheckoutRuntimeError::Validation(
            "cart_id must be a non-nil UUID".to_string(),
        ));
    }
    if tenant_id.is_nil()
        || request_context.tenant_id != tenant_id
        || auth
            .as_ref()
            .is_some_and(|auth| auth.tenant_id != tenant_id || auth.user_id.is_nil())
        || request_context
            .user_id
            .is_some_and(|id| auth.as_ref().map(|auth| auth.user_id) != Some(id))
    {
        return Err(StorefrontStagedCheckoutRuntimeError::CartAccess);
    }
    let cart_id = checkout_input.cart_id;
    let cart_port_context = cart_context(
        tenant_id,
        cart_id,
        request_context,
        auth.as_ref(),
        &idempotency_key,
    );
    let admission = runtime
        .selected_cart_checkout_admission()
        .ok_or(StorefrontStagedCheckoutRuntimeError::TemporarilyUnavailable)?;
    let admitted = tokio::time::timeout(
        Duration::from_millis(cart_port_context.deadline_ms.unwrap_or_default()),
        admission.admit_storefront_checkout_cart(cart_port_context.clone(), cart_id),
    )
    .await
    .map_err(|_| {
        PortError::timeout(
            "cart.checkout_admission_timeout",
            "Cart checkout admission deadline exceeded",
        )
    })
    .and_then(|result| result)
    .map_err(|error| {
        map_owner_port_error(
            &cart_port_context,
            STOREFRONT_STAGED_CHECKOUT_CART_OWNER,
            "read_storefront_cart",
            error,
            StorefrontStagedCheckoutRuntimeError::CartAccess,
        )
    })?;
    let cart = admitted.cart();
    if cart.tenant_id != tenant_id || cart.id != cart_id {
        return Err(StorefrontStagedCheckoutRuntimeError::CartAccess);
    }

    if checkout_input
        .locale
        .as_deref()
        .map(str::trim)
        .is_none_or(str::is_empty)
    {
        checkout_input.locale = cart
            .locale_code
            .clone()
            .or_else(|| Some(request_context.locale.clone()));
    }
    if checkout_input.country_code.is_none() {
        checkout_input.country_code = cart.country_code.clone();
    }
    if checkout_input.region_id.is_none() {
        checkout_input.region_id = cart.region_id;
    }
    let customer_id =
        resolve_customer_id(runtime, tenant_id, request_context, auth.as_ref()).await?;
    if cart.customer_id.is_some() && cart.customer_id != customer_id {
        if auth.is_none() {
            return Err(StorefrontStagedCheckoutRuntimeError::AuthenticationRequired);
        }
        return Err(StorefrontStagedCheckoutRuntimeError::CartAccess);
    }
    let actor_id = auth
        .as_ref()
        .map(|auth| auth.user_id)
        .unwrap_or_else(Uuid::nil);

    // Even an empty requested set needs the selected owner to prove absence
    // during recovery. Never begin fresh payment or cart effects without it.
    let fulfillment_port = runtime
        .selected_fulfillment_execution_port()
        .ok_or(StorefrontStagedCheckoutRuntimeError::TemporarilyUnavailable)?;
    let payment_execution = runtime
        .selected_payment_execution_port()
        .ok_or(StorefrontStagedCheckoutRuntimeError::TemporarilyUnavailable)?;
    let order_projection = runtime
        .selected_checkout_order_projection()
        .ok_or(StorefrontStagedCheckoutRuntimeError::TemporarilyUnavailable)?;
    let event_bus = runtime.event_bus();
    let pricing_resolver = Arc::new(crate::StorefrontCheckoutPricingResolver::new(
        runtime.selected_pricing_read_port(),
        cart_port_context.clone(),
    ));
    let cart_binding = admitted.bind_atomic_checkout(
        UpdateCartContextInput {
            email: None,
            region_id: checkout_input.region_id,
            country_code: checkout_input.country_code.clone(),
            locale_code: checkout_input.locale.clone(),
            selected_shipping_option_id: checkout_input.shipping_option_id,
            shipping_selections: checkout_input.shipping_selections.clone(),
        },
        pricing_resolver,
    );
    if cart_binding.atomic.handle.cart_id() != cart_id {
        return Err(StorefrontStagedCheckoutRuntimeError::CheckoutFailed);
    }
    let (
        Some(inventory),
        Some(product_catalog_read_port),
        Some(settlement),
        Some(lifecycle),
        Some(payment_admission_fence),
        Some(cart_transaction),
    ) = (
        runtime.selected_checkout_inventory(),
        runtime.selected_product_catalog_read_port(),
        runtime.selected_checkout_order_settlement(),
        runtime.selected_checkout_order_lifecycle(),
        runtime.selected_payment_admission_fence(),
        runtime.selected_cart_transaction(),
    )
    else {
        return super::staged_checkout::read_completed_checkout(
            runtime.db_clone(),
            event_bus,
            order_projection,
            fulfillment_port,
            payment_execution,
            cart_binding.atomic.handle,
            cart_binding.atomic.port,
            tenant_id,
            actor_id,
            &idempotency_key,
            &checkout_input,
        )
        .await
        .map_err(|error| map_checkout_error(&cart_port_context, cart_id, actor_id, error.into()))?
        .ok_or(StorefrontStagedCheckoutRuntimeError::TemporarilyUnavailable);
    };
    let reservation_port = inventory.reservation_port();
    let plan_builder = crate::CheckoutPlanBuilder::with_selected_region(
        runtime.db_clone(),
        runtime.selected_storefront_languages(),
        runtime.selected_region_read_port(),
        inventory.availability_port(),
        product_catalog_read_port,
        cart_binding.marketplace_snapshot_read_port,
        runtime.selected_shipping_option_read_port(),
    )
    .with_stored_channel_admission(runtime.stored_channel_admission());
    let pipeline = crate::CheckoutStagePipeline::new(
        runtime.db_clone(),
        event_bus.clone(),
        reservation_port.clone(),
        cart_binding.atomic.port,
        fulfillment_port,
        settlement,
        order_projection,
        lifecycle,
        payment_execution,
        Some(payment_admission_fence.clone()),
        Some(cart_transaction.clone()),
    )
    .with_stored_channel_admission(runtime.stored_channel_admission());
    #[cfg(feature = "marketplace-financial")]
    let pipeline = match runtime.selected_marketplace_financial() {
        Some(financial) => financial.bind_checkout(pipeline),
        None => pipeline,
    };

    let staged = crate::StagedCheckoutService::new(
        plan_builder,
        pipeline,
        cart_binding.atomic.handle,
        runtime.db_clone(),
        event_bus.clone(),
    )
    .with_cart_identity_read_port(cart_binding.identity_read_port);
    let compensation = crate::CheckoutCompensationService::new(
        runtime.db_clone(),
        event_bus,
        reservation_port,
        runtime.selected_order_compensation_port(),
        runtime.selected_payment_compensation_port(),
        Some(payment_admission_fence),
        Some(cart_transaction),
    );

    crate::RecoveringStagedCheckoutService::new(staged, compensation)
        .complete_checkout(tenant_id, actor_id, idempotency_key, checkout_input)
        .await
        .map_err(|error| map_checkout_error(&cart_port_context, cart_id, actor_id, error))
}

async fn resolve_customer_id(
    runtime: &StorefrontCheckoutRuntime,
    tenant_id: Uuid,
    request: &RequestContext,
    auth: Option<&AuthContext>,
) -> Result<Option<Uuid>, StorefrontStagedCheckoutRuntimeError> {
    let Some(auth) = auth else {
        return Ok(None);
    };
    let context =
        crate::storefront_customer::authenticated_customer_context(tenant_id, request, auth);
    match crate::storefront_customer::read_authenticated_customer(
        runtime.customer_read_port(),
        context.clone(),
        tenant_id,
        auth,
    )
    .await
    {
        Ok(customer) => Ok(Some(customer.id)),
        Err(error) if crate::storefront_customer::customer_identity_missing(&error) => Ok(None),
        Err(error) => Err(map_owner_port_error(
            &context,
            STOREFRONT_STAGED_CHECKOUT_CUSTOMER_OWNER,
            "read_customer_projection_by_user",
            error,
            StorefrontStagedCheckoutRuntimeError::CartAccess,
        )),
    }
}

fn cart_context(
    tenant_id: Uuid,
    cart_id: Uuid,
    request_context: &RequestContext,
    auth: Option<&AuthContext>,
    idempotency_key: &str,
) -> PortContext {
    let actor = auth
        .map(|auth| PortActor::user(auth.user_id.to_string()))
        .unwrap_or_else(|| PortActor::service("storefront-checkout"));
    let mut context = PortContext::new(
        tenant_id.to_string(),
        actor,
        request_context.locale.clone(),
        request_context.correlation_id.clone(),
    )
    .with_causation_id(format!("storefront-checkout:cart:{cart_id}"))
    .with_idempotency_key(idempotency_key)
    .with_deadline(Duration::from_secs(2));
    if let Some(auth) = auth {
        context.claims.extend(auth.scopes.iter().cloned());
        context
            .claims
            .extend(auth.permissions.iter().map(ToString::to_string));
    }
    if let Some(channel) = request_context.channel_slug.as_deref() {
        context = context.with_channel(channel.to_string());
    }
    context
}

fn map_owner_port_error(
    context: &PortContext,
    owner: &'static str,
    operation: &'static str,
    error: PortError,
    fallback: StorefrontStagedCheckoutRuntimeError,
) -> StorefrontStagedCheckoutRuntimeError {
    let public = match &error.kind {
        PortErrorKind::Unavailable | PortErrorKind::Timeout if error.retryable => {
            StorefrontStagedCheckoutRuntimeError::TemporarilyUnavailable
        }
        PortErrorKind::Unavailable | PortErrorKind::Timeout => {
            StorefrontStagedCheckoutRuntimeError::CheckoutFailed
        }
        _ => fallback,
    };
    match &error.kind {
        PortErrorKind::Unavailable | PortErrorKind::Timeout | PortErrorKind::InvariantViolation => {
            tracing::error!(
                error = ?error,
                owner,
                operation,
                correlation_id = %context.correlation_id,
                tenant_id = %context.tenant_id,
                actor = ?context.actor,
                channel = ?context.channel,
                locale = %context.locale,
                causation_id = ?context.causation_id,
                traceparent = ?context.traceparent,
                idempotency_key = ?context.idempotency_key,
                deadline_ms = ?context.deadline_ms,
                internal_code = %error.code,
                internal_message = %error.message,
                error_kind = ?error.kind,
                owner_retryable = error.retryable,
                public_code = public.public_code(),
                public_retryable = public.retryable(),
                boundary = STOREFRONT_STAGED_CHECKOUT_BOUNDARY,
                "storefront checkout owner port failed"
            );
        }
        _ => {
            tracing::warn!(
                error = ?error,
                owner,
                operation,
                correlation_id = %context.correlation_id,
                tenant_id = %context.tenant_id,
                actor = ?context.actor,
                channel = ?context.channel,
                locale = %context.locale,
                causation_id = ?context.causation_id,
                traceparent = ?context.traceparent,
                idempotency_key = ?context.idempotency_key,
                deadline_ms = ?context.deadline_ms,
                internal_code = %error.code,
                internal_message = %error.message,
                error_kind = ?error.kind,
                owner_retryable = error.retryable,
                public_code = public.public_code(),
                public_retryable = public.retryable(),
                boundary = STOREFRONT_STAGED_CHECKOUT_BOUNDARY,
                "storefront checkout owner port was rejected"
            );
        }
    }
    public
}

fn map_checkout_error(
    context: &PortContext,
    cart_id: Uuid,
    actor_id: Uuid,
    error: crate::RecoveringStagedCheckoutError,
) -> StorefrontStagedCheckoutRuntimeError {
    if let Some((code, retryable)) = error
        .inventory_adoption_failure()
        .and_then(crate::CheckoutInventoryOrderAdoptionError::bounded_failure)
    {
        let public = if retryable {
            StorefrontStagedCheckoutRuntimeError::TemporarilyUnavailable
        } else {
            StorefrontStagedCheckoutRuntimeError::ReconciliationRequired
        };
        // Owner advice survives all wrappers, but is neither a receipt nor permission to
        // compensate or change keys. Never log the nested owner/journal payload here.
        tracing::warn!(
            owner = STOREFRONT_STAGED_CHECKOUT_OWNER,
            operation = "complete_storefront_checkout",
            correlation_id = %context.correlation_id,
            code,
            retryable,
            public_code = public.public_code(),
            boundary = STOREFRONT_STAGED_CHECKOUT_BOUNDARY,
            "storefront inventory adoption requires recovery of the existing checkout identity"
        );
        return public;
    }
    let (public, error_kind) = match &error {
        crate::RecoveringStagedCheckoutError::StagedAndCompensation {
            compensation: crate::CheckoutCompensationError::ManualReconciliation(_),
            ..
        } => (
            StorefrontStagedCheckoutRuntimeError::ReconciliationRequired,
            "manual_reconciliation",
        ),
        crate::RecoveringStagedCheckoutError::StagedAndCompensation { .. } => (
            StorefrontStagedCheckoutRuntimeError::CompensationPending,
            "compensation_pending",
        ),
        crate::RecoveringStagedCheckoutError::StagedAndJournal { .. } => (
            StorefrontStagedCheckoutRuntimeError::TemporarilyUnavailable,
            "staged_and_journal",
        ),
        crate::RecoveringStagedCheckoutError::Journal(_) => (
            StorefrontStagedCheckoutRuntimeError::TemporarilyUnavailable,
            "journal",
        ),
        crate::RecoveringStagedCheckoutError::Staged(crate::StagedCheckoutError::Operation(
            crate::CheckoutOperationError::CartOwnerRead { retryable: true },
        )) => (
            StorefrontStagedCheckoutRuntimeError::TemporarilyUnavailable,
            "cart_owner_read_retryable",
        ),
        crate::RecoveringStagedCheckoutError::Staged(crate::StagedCheckoutError::Operation(
            crate::CheckoutOperationError::PaymentAdmissionFence { retryable: true },
        ))
        | crate::RecoveringStagedCheckoutError::Staged(crate::StagedCheckoutError::Pipeline(
            crate::CheckoutStagePipelineError::Finalization(
                crate::services::CheckoutFinalizationError::Operation(
                    crate::CheckoutOperationError::PaymentAdmissionFence { retryable: true },
                ),
            ),
        )) => (
            StorefrontStagedCheckoutRuntimeError::TemporarilyUnavailable,
            "payment_admission_fence_retryable",
        ),
        crate::RecoveringStagedCheckoutError::Staged(crate::StagedCheckoutError::Pipeline(
            crate::CheckoutStagePipelineError::Finalization(
                crate::services::CheckoutFinalizationError::Operation(
                    crate::CheckoutOperationError::PaymentAdmissionFence { retryable: false },
                ),
            ),
        )) => (
            StorefrontStagedCheckoutRuntimeError::ReconciliationRequired,
            "payment_admission_fence_unverified",
        ),
        crate::RecoveringStagedCheckoutError::Staged(crate::StagedCheckoutError::Checkout(
            crate::CheckoutError::BoundaryFailure {
                retryable: true, ..
            },
        )) => (
            StorefrontStagedCheckoutRuntimeError::TemporarilyUnavailable,
            "staged_owner_retryable",
        ),
        crate::RecoveringStagedCheckoutError::Staged(crate::StagedCheckoutError::Pipeline(
            crate::CheckoutStagePipelineError::FulfillmentStage(
                crate::CheckoutFulfillmentStageError::Boundary { code, .. },
            ),
        )) if code == rustok_fulfillment_ports::CHECKOUT_FULFILLMENT_MANUAL_RECONCILIATION_CODE => {
            (
                StorefrontStagedCheckoutRuntimeError::ReconciliationRequired,
                "fulfillment_owner_reconciliation",
            )
        }
        crate::RecoveringStagedCheckoutError::Staged(_) => (
            StorefrontStagedCheckoutRuntimeError::CheckoutFailed,
            "staged",
        ),
    };
    tracing::error!(
        error = ?error,
        owner = STOREFRONT_STAGED_CHECKOUT_OWNER,
        correlation_id = %context.correlation_id,
        tenant_id = %context.tenant_id,
        channel = ?context.channel,
        actor_id = %actor_id,
        cart_id = %cart_id,
        operation = "complete_storefront_checkout",
        error_kind,
        public_code = public.public_code(),
        retryable = public.retryable(),
        boundary = STOREFRONT_STAGED_CHECKOUT_BOUNDARY,
        "storefront staged checkout failed"
    );
    public
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request_context() -> RequestContext {
        RequestContext {
            tenant_id: Uuid::from_u128(1),
            user_id: Some(Uuid::from_u128(2)),
            channel_id: Some(Uuid::from_u128(8)),
            channel_slug: Some("page-channel".into()),
            channel_resolution_source: None,
            locale: "fr".into(),
            correlation_id: "original-checkout-request".into(),
        }
    }

    #[test]
    fn checkout_context_keeps_authenticated_caller_and_original_correlation() {
        let request = request_context();
        let auth = AuthContext {
            user_id: request.user_id.unwrap(),
            tenant_id: request.tenant_id,
            session_id: Uuid::from_u128(3),
            permissions: vec![],
            client_id: None,
            scopes: vec!["storefront:cart".into()],
            grant_type: "authorization_code".into(),
        };
        let context = cart_context(
            request.tenant_id,
            Uuid::from_u128(4),
            &request,
            Some(&auth),
            "original-key",
        );
        assert_eq!(context.actor, PortActor::user(auth.user_id.to_string()));
        assert_eq!(context.claims, auth.scopes);
        assert_eq!(context.correlation_id, request.correlation_id);
        assert_eq!(context.locale, request.locale);
        assert_eq!(context.idempotency_key.as_deref(), Some("original-key"));
        assert_eq!(context.deadline_ms, Some(2000));
        assert!(context.causation_id.is_some());
    }

    #[test]
    fn checkout_guest_is_service_not_nil_user() {
        let mut request = request_context();
        request.user_id = None;
        let context = cart_context(
            request.tenant_id,
            Uuid::from_u128(4),
            &request,
            None,
            "original-key",
        );
        assert_eq!(context.actor, PortActor::service("storefront-checkout"));
        assert_eq!(context.correlation_id, request.correlation_id);
        assert!(context.claims.is_empty());
    }

    #[test]
    fn staged_cart_pricing_retains_owner_retryability_at_final_boundary() {
        let request = request_context();
        let cart_id = Uuid::from_u128(4);
        let context = cart_context(request.tenant_id, cart_id, &request, None, "original-key");
        for kind in [PortErrorKind::Unavailable, PortErrorKind::Timeout] {
            for retryable in [false, true] {
                let error = crate::RecoveringStagedCheckoutError::Staged(
                    crate::StagedCheckoutError::Checkout(crate::CheckoutError::BoundaryFailure {
                        stage: "cart_prepare_checkout",
                        kind: kind.clone(),
                        code: "pricing.checkout_resolution_unavailable".into(),
                        message: "private-owner-details".into(),
                        retryable,
                    }),
                );
                let public = map_checkout_error(&context, cart_id, Uuid::nil(), error);
                assert_eq!(public.retryable(), retryable);
                assert!(!public.public_message().contains("private-owner-details"));
            }
        }
    }

    #[test]
    fn inventory_adoption_preserves_advice_and_reconciliation_through_all_error_wrappers() {
        let request = request_context();
        let cart_id = Uuid::from_u128(4);
        let context = cart_context(request.tenant_id, cart_id, &request, None, "original-key");
        for retryable in [false, true] {
            for wrapper in 0..3 {
                let pipeline = crate::CheckoutStagePipelineError::OrderStage(Box::new(
                    crate::CheckoutOrderStageError::Creation(
                        crate::CheckoutOrderCreationError::Adoption(
                            crate::CheckoutInventoryOrderAdoptionError::Boundary {
                                code: "inventory.adoption_unverified".to_string(),
                                message: "Existing checkout identity requires recovery",
                                retryable,
                            },
                        ),
                    ),
                ));
                let error = match wrapper {
                    0 => crate::RecoveringStagedCheckoutError::Staged(
                        crate::StagedCheckoutError::Pipeline(pipeline),
                    ),
                    1 => crate::RecoveringStagedCheckoutError::Staged(
                        crate::StagedCheckoutError::PipelineAndJournal {
                            pipeline: Box::new(pipeline),
                            journal: crate::CheckoutOperationError::Database(
                                sea_orm::DbErr::Custom("private-journal-diagnostic".to_string()),
                            ),
                        },
                    ),
                    _ => crate::RecoveringStagedCheckoutError::StagedAndJournal {
                        staged: Box::new(crate::StagedCheckoutError::Pipeline(pipeline)),
                        journal: crate::CheckoutOperationError::Database(sea_orm::DbErr::Custom(
                            "private-journal-diagnostic".to_string(),
                        )),
                    },
                };
                let public = map_checkout_error(&context, cart_id, Uuid::nil(), error);
                assert_eq!(public.retryable(), retryable);
                if !retryable {
                    assert!(matches!(
                        public,
                        StorefrontStagedCheckoutRuntimeError::ReconciliationRequired
                    ));
                }
                assert!(
                    !public
                        .public_message()
                        .contains("private-journal-diagnostic")
                );
            }
        }
    }
}
