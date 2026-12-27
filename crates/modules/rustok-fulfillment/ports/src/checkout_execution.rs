use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{FulfillmentResponse, FulfillmentStatusKind};

pub const CHECKOUT_FULFILLMENT_MANUAL_RECONCILIATION_CODE: &str =
    "fulfillment.checkout_execution_manual_reconciliation";

/// One owner authority for atomic checkout-set creation/adoption and exact recovery.
/// Ensure returns dense index order; read returns the requested plan order. The
/// owner validates stored operation identity and plan hash, tenant/caller policy,
/// deadlines, and idempotency before returning the exact complete set.
#[async_trait]
pub trait CheckoutFulfillmentExecutionPort: Send + Sync {
    async fn ensure_checkout_fulfillments(
        &self,
        context: PortContext,
        request: EnsureCheckoutFulfillmentsRequest,
    ) -> Result<Vec<FulfillmentResponse>, PortError>;

    async fn read_checkout_fulfillments(
        &self,
        context: PortContext,
        request: ReadCheckoutFulfillmentsRequest,
    ) -> Result<Vec<FulfillmentResponse>, PortError>;
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EnsureCheckoutFulfillmentsRequest {
    pub checkout_operation_id: Uuid,
    pub order_id: Uuid,
    pub customer_id: Option<Uuid>,
    pub order_plan_hash: String,
    pub plans: Vec<CheckoutFulfillmentCommand>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReadCheckoutFulfillmentsRequest {
    pub checkout_operation_id: Uuid,
    pub order_id: Uuid,
    pub customer_id: Option<Uuid>,
    pub order_plan_hash: String,
    pub expected_plans: Vec<CheckoutFulfillmentCommand>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CheckoutFulfillmentCommand {
    pub index: u32,
    pub shipping_option_id: Option<Uuid>,
    pub carrier: Option<String>,
    pub tracking_number: Option<String>,
    pub items: Vec<CheckoutFulfillmentItemCommand>,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CheckoutFulfillmentItemCommand {
    pub order_line_item_id: Uuid,
    pub cart_line_item_id: Uuid,
    pub quantity: i32,
    pub metadata: Value,
}

/// Register one execution authority; ensure and recovery must not be split.
#[derive(Clone, Default)]
pub struct CheckoutFulfillmentExecutionBinding {
    port: Option<Arc<dyn CheckoutFulfillmentExecutionPort>>,
}

impl CheckoutFulfillmentExecutionBinding {
    pub fn register(
        &mut self,
        port: Arc<dyn CheckoutFulfillmentExecutionPort>,
    ) -> Result<(), PortError> {
        if self.port.is_some() {
            return Err(PortError::conflict(
                "fulfillment.checkout_execution_already_registered",
                "Fulfillment checkout execution is already registered",
            ));
        }
        self.port = Some(port);
        Ok(())
    }

    pub fn port(&self) -> Option<Arc<dyn CheckoutFulfillmentExecutionPort>> {
        self.port.clone()
    }
}

/// The consumer can verify returned projection facts without accessing owner
/// storage. Persisted operation identity and plan hash remain owner evidence.
/// Call with plans in response order (ensure: dense index order; read: request order).
pub fn validate_checkout_fulfillment_response(
    tenant_id: Uuid,
    order_id: Uuid,
    customer_id: Option<Uuid>,
    plans: &[CheckoutFulfillmentCommand],
    fulfillments: &[FulfillmentResponse],
) -> Result<(), PortError> {
    let mismatch = || {
        PortError::conflict(
            CHECKOUT_FULFILLMENT_MANUAL_RECONCILIATION_CODE,
            "checkout fulfillment requires manual reconciliation",
        )
    };
    if tenant_id.is_nil() || order_id.is_nil() || plans.len() != fulfillments.len() {
        return Err(mismatch());
    }
    let mut parent_ids = HashSet::new();
    let mut item_ids = HashSet::new();
    for (plan, fulfillment) in plans.iter().zip(fulfillments) {
        if fulfillment.id.is_nil()
            || !parent_ids.insert(fulfillment.id)
            || fulfillment.tenant_id != tenant_id
            || fulfillment.order_id != order_id
            || fulfillment.customer_id != customer_id
            || fulfillment.shipping_option_id != plan.shipping_option_id
            || fulfillment.carrier != plan.carrier
            || fulfillment.tracking_number != plan.tracking_number
            || !matches!(
                fulfillment.status_kind(),
                FulfillmentStatusKind::Pending
                    | FulfillmentStatusKind::Shipped
                    | FulfillmentStatusKind::Delivered
            )
            || fulfillment.items.len() != plan.items.len()
        {
            return Err(mismatch());
        }
        let expected = plan
            .items
            .iter()
            .map(|item| {
                (
                    item.order_line_item_id,
                    (item.cart_line_item_id, item.quantity),
                )
            })
            .collect::<BTreeMap<_, _>>();
        if expected.len() != plan.items.len() {
            return Err(mismatch());
        }
        let mut actual = BTreeMap::new();
        for item in &fulfillment.items {
            let cart_line = item
                .metadata
                .get("checkout")
                .and_then(|v| v.get("cart_line_item_id"))
                .and_then(Value::as_str)
                .and_then(|v| Uuid::parse_str(v).ok())
                .ok_or_else(mismatch)?;
            if item.id.is_nil()
                || !item_ids.insert(item.id)
                || item.fulfillment_id != fulfillment.id
                || item.quantity <= 0
                || item.shipped_quantity < 0
                || item.delivered_quantity < 0
                || item.delivered_quantity > item.shipped_quantity
                || item.shipped_quantity > item.quantity
                || actual
                    .insert(item.order_line_item_id, (cart_line, item.quantity))
                    .is_some()
            {
                return Err(mismatch());
            }
        }
        if actual != expected {
            return Err(mismatch());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FulfillmentItemResponse;
    use chrono::Utc;
    use serde_json::json;

    struct Delegate;
    #[async_trait]
    impl CheckoutFulfillmentExecutionPort for Delegate {
        async fn ensure_checkout_fulfillments(
            &self,
            _: PortContext,
            _: EnsureCheckoutFulfillmentsRequest,
        ) -> Result<Vec<FulfillmentResponse>, PortError> {
            Err(PortError::unavailable(
                "fixture.unavailable",
                "fixture unavailable",
            ))
        }
        async fn read_checkout_fulfillments(
            &self,
            _: PortContext,
            _: ReadCheckoutFulfillmentsRequest,
        ) -> Result<Vec<FulfillmentResponse>, PortError> {
            Err(PortError::unavailable(
                "fixture.unavailable",
                "fixture unavailable",
            ))
        }
    }

    #[test]
    fn checkout_execution_binding_refuses_duplicate_authority() {
        let mut binding = CheckoutFulfillmentExecutionBinding::default();
        assert!(binding.port().is_none());
        let port: Arc<dyn CheckoutFulfillmentExecutionPort> = Arc::new(Delegate);
        binding.register(port.clone()).unwrap();
        assert!(Arc::ptr_eq(&binding.port().unwrap(), &port));
        assert_eq!(
            binding.register(Arc::new(Delegate)).unwrap_err().code,
            "fulfillment.checkout_execution_already_registered"
        );
    }

    #[test]
    fn checkout_response_requires_exact_active_set_and_item_provenance() {
        let tenant = Uuid::new_v4();
        let order = Uuid::new_v4();
        let customer = Some(Uuid::new_v4());
        let option = Some(Uuid::new_v4());
        let id = Uuid::new_v4();
        let line = Uuid::new_v4();
        let cart_line = Uuid::new_v4();
        let now = Utc::now();
        let plan = CheckoutFulfillmentCommand {
            index: 0,
            shipping_option_id: option,
            carrier: None,
            tracking_number: None,
            items: vec![CheckoutFulfillmentItemCommand {
                order_line_item_id: line,
                cart_line_item_id: cart_line,
                quantity: 2,
                metadata: json!({}),
            }],
            metadata: json!({}),
        };
        let row = FulfillmentResponse {
            id,
            tenant_id: tenant,
            order_id: order,
            customer_id: customer,
            shipping_option_id: option,
            status: "pending".into(),
            carrier: None,
            tracking_number: None,
            delivered_note: None,
            cancellation_reason: None,
            items: vec![FulfillmentItemResponse {
                id: Uuid::new_v4(),
                fulfillment_id: id,
                order_line_item_id: line,
                quantity: 2,
                shipped_quantity: 0,
                delivered_quantity: 0,
                metadata: json!({"checkout":{"cart_line_item_id":cart_line}}),
                created_at: now,
                updated_at: now,
            }],
            metadata: json!({}),
            created_at: now,
            updated_at: now,
            shipped_at: None,
            delivered_at: None,
            cancelled_at: None,
        };
        let validate = |rows: &[FulfillmentResponse]| {
            validate_checkout_fulfillment_response(
                tenant,
                order,
                customer,
                std::slice::from_ref(&plan),
                rows,
            )
        };
        assert!(validate(std::slice::from_ref(&row)).is_ok());
        assert!(validate(&[]).is_err());
        assert!(validate(&[row.clone(), row.clone()]).is_err());
        assert!(validate_checkout_fulfillment_response(tenant, order, customer, &[], &[]).is_ok());
        assert!(
            validate_checkout_fulfillment_response(
                tenant,
                order,
                customer,
                &[],
                std::slice::from_ref(&row)
            )
            .is_err()
        );
        for broken in [
            {
                let mut x = row.clone();
                x.tenant_id = Uuid::new_v4();
                x
            },
            {
                let mut x = row.clone();
                x.order_id = Uuid::new_v4();
                x
            },
            {
                let mut x = row.clone();
                x.customer_id = None;
                x
            },
            {
                let mut x = row.clone();
                x.shipping_option_id = None;
                x
            },
            {
                let mut x = row.clone();
                x.status = "cancelled".into();
                x
            },
            {
                let mut x = row.clone();
                x.status = "unknown".into();
                x
            },
            {
                let mut x = row.clone();
                x.items[0].metadata = json!({});
                x
            },
            {
                let mut x = row.clone();
                x.items[0].quantity = 1;
                x
            },
            {
                let mut x = row.clone();
                x.items[0].fulfillment_id = Uuid::new_v4();
                x
            },
            {
                let mut x = row.clone();
                x.items[0].delivered_quantity = 1;
                x
            },
        ] {
            assert_eq!(
                validate(&[broken]).unwrap_err().code,
                "fulfillment.checkout_execution_manual_reconciliation"
            );
        }
    }
}
