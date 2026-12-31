//! Selected public Cart promotion operations, shared by the admin transports.
use rustok_api::{PortContext, PortError, PortErrorKind};
use rustok_cart_ports::{
    CartPromotionPort, CartPromotionPreview, CartPromotionRequest, CartResponse,
    validate_cart_promotion_preview, validate_cart_promotion_result,
};
use std::{sync::Arc, time::Duration};
use uuid::Uuid;

fn selected(
    port: Option<Arc<dyn CartPromotionPort>>,
) -> Result<Arc<dyn CartPromotionPort>, PortError> {
    port.ok_or_else(|| {
        PortError::unavailable(
            "cart.promotion_unavailable",
            "Cart promotion provider is unavailable",
        )
    })
}

fn tenant(context: &PortContext, request: &CartPromotionRequest) -> Result<Uuid, PortError> {
    Uuid::parse_str(&context.tenant_id)
        .ok()
        .filter(|id| !id.is_nil() && !request.cart_id.is_nil())
        .ok_or_else(|| {
            PortError::validation(
                "cart.promotion_scope_invalid",
                "Cart promotion scope is invalid",
            )
        })
}

pub async fn read_cart_promotion_preview(
    port: Option<Arc<dyn CartPromotionPort>>,
    context: PortContext,
    request: CartPromotionRequest,
) -> Result<CartPromotionPreview, PortError> {
    let tenant = tenant(&context, &request)?;
    context.require_deadline_semantics()?;
    let deadline = Duration::from_millis(context.deadline_ms.unwrap_or(0).min(2000));
    let preview = tokio::time::timeout(
        deadline,
        selected(port)?.read_cart_promotion_preview(context, request.clone()),
    )
    .await
    .map_err(|_| {
        PortError::timeout(
            "cart.promotion_preview_timeout",
            "Cart promotion preview timed out",
        )
    })??;
    validate_cart_promotion_preview(tenant, &request, &preview)?;
    Ok(preview)
}

pub async fn apply_cart_promotion(
    port: Option<Arc<dyn CartPromotionPort>>,
    context: PortContext,
    request: CartPromotionRequest,
) -> Result<CartResponse, PortError> {
    let tenant = tenant(&context, &request)?;
    context.require_write_semantics()?;
    let deadline = Duration::from_millis(context.deadline_ms.unwrap_or(0).min(2000));
    let result = tokio::time::timeout(
        deadline,
        selected(port)?.apply_cart_promotion(context, request.clone()),
    )
    .await
    .map_err(|_| {
        PortError::timeout(
            "cart.promotion_apply_timeout",
            "Cart promotion outcome is unknown",
        )
    })
    .and_then(|result| result)
    .and_then(|cart| {
        validate_cart_promotion_result(tenant, &request, &cart)?;
        Ok(cart)
    });
    // The existing promotion contract has no durable cross-request receipt.
    // Do not encourage a blind retry when the selected provider may have written.
    result.map_err(|mut error| {
        if matches!(
            error.kind,
            PortErrorKind::Timeout | PortErrorKind::Unavailable | PortErrorKind::InvariantViolation
        ) {
            error.retryable = false;
        }
        error
    })
}

/// A selected remote owner is not a trusted source of public error text.
pub fn public_promotion_error_message(error: &PortError) -> &'static str {
    match error.kind {
        PortErrorKind::Validation => "Invalid Cart promotion request",
        PortErrorKind::NotFound => "Cart or promotion target not found",
        PortErrorKind::Forbidden => "Cart promotion access denied",
        PortErrorKind::Conflict => "Cart promotion conflicts with current Cart state",
        PortErrorKind::Unavailable | PortErrorKind::Timeout | PortErrorKind::InvariantViolation => {
            "Cart promotion is temporarily unavailable"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal::Decimal;
    use rustok_api::{HostRuntimeContext, PortActor};
    use rustok_cart_ports::{
        CartPromotionKind, CartPromotionKindRequest, CartPromotionScopeRequest,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Selected {
        calls: AtomicUsize,
        foreign: bool,
        stall: bool,
    }
    #[async_trait::async_trait]
    impl CartPromotionPort for Selected {
        async fn read_cart_promotion_preview(
            &self,
            context: PortContext,
            request: CartPromotionRequest,
        ) -> Result<CartPromotionPreview, PortError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.stall {
                std::future::pending::<()>().await;
            }
            Ok(CartPromotionPreview {
                tenant_id: Uuid::parse_str(&context.tenant_id).unwrap(),
                cart_id: if self.foreign {
                    Uuid::new_v4()
                } else {
                    request.cart_id
                },
                scope: request.scope,
                source_id: request.source_id,
                requested_amount: request.amount,
                kind: CartPromotionKind::FixedDiscount,
                line_item_id: request.line_item_id,
                currency_code: "EUR".into(),
                base_amount: Decimal::from(2),
                adjustment_amount: Decimal::ONE,
                adjusted_amount: Decimal::ONE,
            })
        }
        async fn apply_cart_promotion(
            &self,
            _: PortContext,
            _: CartPromotionRequest,
        ) -> Result<CartResponse, PortError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.stall {
                std::future::pending::<()>().await;
            }
            Err(PortError::unavailable(
                "private.provider",
                "private owner data",
            ))
        }
    }

    fn request() -> (PortContext, CartPromotionRequest) {
        let ctx = PortContext::new(
            Uuid::new_v4().to_string(),
            PortActor::user(Uuid::new_v4().to_string()),
            "en",
            "promotion",
        )
        .with_deadline(Duration::from_millis(30))
        .with_idempotency_key("one-invocation");
        let req = CartPromotionRequest {
            cart_id: Uuid::new_v4(),
            line_item_id: None,
            scope: CartPromotionScopeRequest::Shipping,
            kind: CartPromotionKindRequest::FixedDiscount,
            source_id: "promotion".into(),
            amount: Decimal::ONE,
            metadata: serde_json::Value::Null,
        };
        (ctx, req)
    }

    #[tokio::test]
    async fn selected_promotion_refuses_foreign_preview_and_explicit_withdrawal() {
        let (context, request) = request();
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let owner = Arc::new(Selected {
            calls: AtomicUsize::new(0),
            foreign: true,
            stall: false,
        });
        let port: Arc<dyn CartPromotionPort> = owner.clone();
        let host = HostRuntimeContext::new(db)
            .with_shared_value(port.clone())
            .with_shared_value(Some(port));
        let error = read_cart_promotion_preview(
            crate::graphql_runtime::selected_cart_promotion_from_host(&host),
            context.clone(),
            request.clone(),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "cart.promotion_preview_mismatch");
        let withdrawn = host.with_shared_value::<Option<Arc<dyn CartPromotionPort>>>(None);
        let error = apply_cart_promotion(
            crate::graphql_runtime::selected_cart_promotion_from_host(&withdrawn),
            context,
            request,
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "cart.promotion_unavailable");
        assert_eq!(owner.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn stalled_selected_promotion_is_bounded_and_write_retry_is_not_promised() {
        let (context, request) = request();
        let owner = Arc::new(Selected {
            calls: AtomicUsize::new(0),
            foreign: false,
            stall: true,
        });
        let error =
            read_cart_promotion_preview(Some(owner.clone()), context.clone(), request.clone())
                .await
                .unwrap_err();
        assert_eq!(error.code, "cart.promotion_preview_timeout");
        let error = apply_cart_promotion(Some(owner.clone()), context, request)
            .await
            .unwrap_err();
        assert_eq!(error.code, "cart.promotion_apply_timeout");
        assert!(!error.retryable);
        assert_eq!(owner.calls.load(Ordering::SeqCst), 2);
    }
}
