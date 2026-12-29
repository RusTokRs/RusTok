use crate::PaymentCollectionResponse;
use async_trait::async_trait;
use rust_decimal::Decimal;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

#[async_trait]
pub trait CheckoutPaymentExecutionPort: Send + Sync {
    async fn prepare_checkout_collection(
        &self,
        context: PortContext,
        request: PrepareCheckoutPaymentCollectionRequest,
    ) -> Result<PaymentCollectionResponse, PortError>;

    async fn authorize_checkout_collection(
        &self,
        context: PortContext,
        request: AuthorizeCheckoutPaymentCollectionRequest,
    ) -> Result<PaymentCollectionResponse, PortError>;

    async fn capture_checkout_collection(
        &self,
        context: PortContext,
        request: CaptureCheckoutPaymentCollectionRequest,
    ) -> Result<PaymentCollectionResponse, PortError>;

    async fn read_checkout_collection(
        &self,
        context: PortContext,
        request: ReadCheckoutPaymentCollectionRequest,
    ) -> Result<PaymentCollectionResponse, PortError>;
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CheckoutPaymentIdentity {
    pub checkout_operation_id: Uuid,
    pub cart_id: Uuid,
    pub order_id: Uuid,
    pub customer_id: Option<Uuid>,
    pub currency_code: String,
    pub amount: Decimal,
    pub order_plan_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PrepareCheckoutPaymentCollectionRequest {
    pub identity: CheckoutPaymentIdentity,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AuthorizeCheckoutPaymentCollectionRequest {
    pub identity: CheckoutPaymentIdentity,
    pub collection_id: Uuid,
    pub provider_id: Option<String>,
    pub provider_payment_id: Option<String>,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CaptureCheckoutPaymentCollectionRequest {
    pub identity: CheckoutPaymentIdentity,
    pub collection_id: Uuid,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReadCheckoutPaymentCollectionRequest {
    pub identity: CheckoutPaymentIdentity,
    pub collection_id: Uuid,
}

pub fn validate_checkout_payment_identity(
    identity: &CheckoutPaymentIdentity,
) -> Result<(), PortError> {
    if identity.checkout_operation_id.is_nil()
        || identity.cart_id.is_nil()
        || identity.order_id.is_nil()
        || identity.amount <= Decimal::ZERO
    {
        return Err(PortError::validation(
            "payment.checkout_identity_invalid",
            "checkout payment identity contains invalid UUID or amount fields",
        ));
    }
    if matches!(identity.customer_id, Some(id) if id.is_nil()) {
        return Err(PortError::validation(
            "payment.checkout_customer_id_nil",
            "checkout payment customer_id must not be a nil UUID",
        ));
    }
    let currency = identity.currency_code.trim();
    if currency.len() != 3
        || !currency
            .chars()
            .all(|character| character.is_ascii_alphabetic())
    {
        return Err(PortError::validation(
            "payment.checkout_currency_invalid",
            "checkout payment currency must be a three-letter alphabetic code",
        ));
    }
    let plan_hash = identity.order_plan_hash.trim();
    if plan_hash.len() != 64 || !plan_hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(PortError::validation(
            "payment.checkout_plan_hash_invalid",
            "checkout payment order plan hash must be a 64-character hexadecimal value",
        ));
    }
    Ok(())
}

pub fn validate_optional_checkout_payment_collection_identity(
    collection: &PaymentCollectionResponse,
    identity: &CheckoutPaymentIdentity,
) -> Result<(), PortError> {
    let checkout = collection.metadata.get("checkout");
    if let Some(operation_id) = checkout
        .and_then(|value| value.get("operation_id"))
        .and_then(Value::as_str)
        && operation_id != identity.checkout_operation_id.to_string()
    {
        return Err(PortError::conflict(
            "payment.checkout_collection_operation_conflict",
            "payment collection belongs to another checkout operation",
        ));
    }
    if let Some(plan_hash) = checkout
        .and_then(|value| value.get("order_plan_hash"))
        .and_then(Value::as_str)
        && plan_hash != identity.order_plan_hash
    {
        return Err(PortError::conflict(
            "payment.checkout_collection_plan_conflict",
            "payment collection belongs to another checkout order plan",
        ));
    }
    Ok(())
}

pub fn validate_checkout_payment_collection_identity(
    collection: &PaymentCollectionResponse,
    tenant_id: Uuid,
    identity: &CheckoutPaymentIdentity,
) -> Result<(), PortError> {
    // INVARIANT: In-memory verification ensuring the payment collection response belongs to the active tenant.
    if tenant_id.is_nil()
        || collection.id.is_nil()
        || collection.tenant_id != tenant_id
        || collection.cart_id != Some(identity.cart_id)
        || collection.order_id != Some(identity.order_id)
        || collection.customer_id != identity.customer_id
        || !collection
            .currency_code
            .eq_ignore_ascii_case(identity.currency_code.as_str())
        || collection.amount != identity.amount
    {
        return Err(PortError::conflict(
            "payment.checkout_collection_identity_conflict",
            "payment collection does not match the checkout identity",
        ));
    }
    validate_optional_checkout_payment_collection_identity(collection, identity)?;
    let checkout = collection
        .metadata
        .get("checkout")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            PortError::conflict(
                "payment.checkout_collection_identity_missing",
                "payment collection has no checkout identity",
            )
        })?;
    if checkout.get("operation_id").and_then(Value::as_str)
        != Some(identity.checkout_operation_id.to_string().as_str())
        || checkout.get("order_plan_hash").and_then(Value::as_str)
            != Some(identity.order_plan_hash.as_str())
    {
        return Err(PortError::conflict(
            "payment.checkout_collection_identity_conflict",
            "payment collection has mismatched checkout identity",
        ));
    }
    Ok(())
}

/// Validate a selected outcome before a consumer records/adopts it. Once bound,
/// the collection ID is immutable; an unverified effect must reconcile, not unwind.
pub const CHECKOUT_PAYMENT_MANUAL_RECONCILIATION_CODE: &str =
    "payment.checkout_execution_manual_reconciliation";

pub fn validate_checkout_payment_response(
    tenant_id: Uuid,
    identity: &CheckoutPaymentIdentity,
    expected_collection_id: Option<Uuid>,
    collection: &PaymentCollectionResponse,
) -> Result<(), PortError> {
    let invalid = || {
        PortError::invariant_violation(
            CHECKOUT_PAYMENT_MANUAL_RECONCILIATION_CODE,
            "Checkout Payment response does not prove the requested identity",
        )
    };
    validate_checkout_payment_identity(identity).map_err(|_| invalid())?;
    validate_checkout_payment_collection_identity(collection, tenant_id, identity)
        .map_err(|_| invalid())?;
    crate::validate_payment_collection_projection_response(
        tenant_id,
        &crate::ReadPaymentCollectionProjectionRequest {
            collection_id: collection.id,
        },
        collection,
    )
    .map_err(|_| invalid())?;
    if expected_collection_id.is_some_and(|id| id != collection.id) {
        return Err(invalid());
    }
    Ok(())
}

/// Known public owner codes are the only text retained from an arbitrary adapter.
pub fn checkout_payment_execution_error_code(code: &str) -> &'static str {
    match code {
        "payment.checkout_authorize_request_invalid" => {
            "payment.checkout_authorize_request_invalid"
        }
        "payment.checkout_authorize_state_conflict" => "payment.checkout_authorize_state_conflict",
        "payment.checkout_capture_state_conflict" => "payment.checkout_capture_state_conflict",
        "payment.checkout_collection_id_invalid" => "payment.checkout_collection_id_invalid",
        "payment.checkout_collection_identity_conflict" => {
            "payment.checkout_collection_identity_conflict"
        }
        "payment.checkout_collection_identity_missing" => {
            "payment.checkout_collection_identity_missing"
        }
        "payment.checkout_collection_operation_conflict" => {
            "payment.checkout_collection_operation_conflict"
        }
        "payment.checkout_collection_plan_conflict" => "payment.checkout_collection_plan_conflict",
        "payment.checkout_currency_invalid" => "payment.checkout_currency_invalid",
        "payment.checkout_customer_id_nil" => "payment.checkout_customer_id_nil",
        "payment.checkout_execution_commit_checkpoint_failed" => {
            "payment.checkout_execution_commit_checkpoint_failed"
        }
        "payment.checkout_execution_local_persistence_failed" => {
            "payment.checkout_execution_local_persistence_failed"
        }
        "payment.checkout_execution_manual_reconciliation" => {
            "payment.checkout_execution_manual_reconciliation"
        }
        "payment.checkout_execution_provider_checkpoint_failed" => {
            "payment.checkout_execution_provider_checkpoint_failed"
        }
        "payment.checkout_execution_provider_failure_checkpoint_failed" => {
            "payment.checkout_execution_provider_failure_checkpoint_failed"
        }
        "payment.checkout_execution_reconciliation_checkpoint_failed" => {
            "payment.checkout_execution_reconciliation_checkpoint_failed"
        }
        "payment.checkout_execution_reconciliation_mark_failed" => {
            "payment.checkout_execution_reconciliation_mark_failed"
        }
        "payment.checkout_execution_state_conflict" => "payment.checkout_execution_state_conflict",
        "payment.checkout_execution_validation" => "payment.checkout_execution_validation",
        "payment.checkout_identity_invalid" => "payment.checkout_identity_invalid",
        "payment.checkout_operation_id_invalid" => "payment.checkout_operation_id_invalid",
        "payment.checkout_plan_hash_invalid" => "payment.checkout_plan_hash_invalid",
        "payment.collection_id_nil" => "payment.collection_id_nil",
        "payment.collection_not_found" => "payment.collection_not_found",
        "payment.database_unavailable" => "payment.database_unavailable",
        "payment.invalid_transition" => "payment.invalid_transition",
        "payment.payment_not_found" => "payment.payment_not_found",
        "payment.provider_idempotency_key_required" => "payment.provider_idempotency_key_required",
        "payment.provider_identity_conflict" => "payment.provider_identity_conflict",
        "payment.provider_invalid_response" => "payment.provider_invalid_response",
        "payment.provider_metadata_invalid" => "payment.provider_metadata_invalid",
        "payment.provider_not_configured" => "payment.provider_not_configured",
        "payment.provider_operation_invalid" => "payment.provider_operation_invalid",
        "payment.provider_outcome_unknown" => "payment.provider_outcome_unknown",
        "payment.provider_rejected" => "payment.provider_rejected",
        "payment.provider_request_encoding_failed" => "payment.provider_request_encoding_failed",
        "payment.provider_result_encoding_failed" => "payment.provider_result_encoding_failed",
        "payment.provider_timeout" => "payment.provider_timeout",
        "payment.provider_unavailable" => "payment.provider_unavailable",
        "payment.refund_not_found" => "payment.refund_not_found",
        "payment.tenant_id_invalid" => "payment.tenant_id_invalid",
        "payment.validation" => "payment.validation",
        "port.deadline_required" => "port.deadline_required",
        "port.idempotency_key_required" => "port.idempotency_key_required",
        _ => "payment.checkout_execution_boundary_error",
    }
}
