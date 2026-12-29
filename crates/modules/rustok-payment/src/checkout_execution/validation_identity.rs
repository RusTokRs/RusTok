use super::*;

pub(crate) struct JournaledProviderResult {
    pub(crate) operation_id: Uuid,
    pub(crate) result: PaymentProviderOperationResult,
}

pub(crate) use rustok_payment_ports::{
    validate_checkout_payment_collection_identity as validate_collection,
    validate_checkout_payment_identity as validate_identity,
    validate_optional_checkout_payment_collection_identity as validate_optional_collection_identity,
};

pub(crate) fn checkout_stage_metadata(
    base: Value,
    identity: &CheckoutPaymentIdentity,
    stage: &str,
) -> Value {
    let mut root = match base {
        Value::Object(root) => root,
        _ => Default::default(),
    };
    let mut checkout = root
        .remove("checkout")
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    checkout.insert(
        "operation_id".to_string(),
        Value::String(identity.checkout_operation_id.to_string()),
    );
    checkout.insert(
        "order_id".to_string(),
        Value::String(identity.order_id.to_string()),
    );
    checkout.insert(
        "order_plan_hash".to_string(),
        Value::String(identity.order_plan_hash.clone()),
    );
    checkout.insert(
        "payment_stage".to_string(),
        Value::String(stage.to_string()),
    );
    root.insert("checkout".to_string(), Value::Object(checkout));
    root.insert(
        "commerce_orchestration".to_string(),
        serde_json::json!({"operation": format!("checkout_payment_{stage}")}),
    );
    Value::Object(root)
}

pub(crate) fn provider_id_for_collection(collection: &PaymentCollectionResponse) -> String {
    collection
        .provider_id
        .clone()
        .unwrap_or_else(|| MANUAL_PAYMENT_PROVIDER_ID.to_string())
}

#[cfg(test)]
mod validation_identity_tests {
    use super::*;

    fn valid_identity() -> CheckoutPaymentIdentity {
        CheckoutPaymentIdentity {
            checkout_operation_id: Uuid::new_v4(),
            cart_id: Uuid::new_v4(),
            order_id: Uuid::new_v4(),
            customer_id: Some(Uuid::new_v4()),
            currency_code: "USD".to_string(),
            amount: Decimal::new(100, 0),
            order_plan_hash: "a".repeat(64),
        }
    }

    #[test]
    fn validate_identity_accepts_valid() {
        assert!(validate_identity(&valid_identity()).is_ok());
    }

    #[test]
    fn validate_identity_rejects_nil_uuids() {
        let mut id = valid_identity();
        id.checkout_operation_id = Uuid::nil();
        assert_eq!(
            validate_identity(&id).unwrap_err().code,
            "payment.checkout_identity_invalid"
        );

        let mut id = valid_identity();
        id.cart_id = Uuid::nil();
        assert_eq!(
            validate_identity(&id).unwrap_err().code,
            "payment.checkout_identity_invalid"
        );

        let mut id = valid_identity();
        id.order_id = Uuid::nil();
        assert_eq!(
            validate_identity(&id).unwrap_err().code,
            "payment.checkout_identity_invalid"
        );

        let mut id = valid_identity();
        id.customer_id = Some(Uuid::nil());
        assert_eq!(
            validate_identity(&id).unwrap_err().code,
            "payment.checkout_customer_id_nil"
        );
    }
}
