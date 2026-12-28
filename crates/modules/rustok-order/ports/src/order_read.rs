use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    OrderChangeResponse, OrderChangeStatusKind, OrderResponse, OrderReturnResponse,
    OrderReturnStatusKind, OrderStatusKind,
};

/// Transport-neutral order-owner boundary for complete order and post-order projection reads.
#[async_trait]
pub trait OrderReadPort: Send + Sync {
    /// Saved SKU/quantity bindings only; the complete nonempty batch must belong to one
    /// tenant-owned Order. There is no default implementation or embedded fallback.
    async fn read_order_line_inventory_bindings(
        &self,
        context: PortContext,
        request: ReadOrderLineInventoryBindingsRequest,
    ) -> Result<OrderLineInventoryBindingsSnapshot, PortError>;

    async fn read_order_projection(
        &self,
        context: PortContext,
        request: ReadOrderProjectionRequest,
    ) -> Result<OrderResponse, PortError>;

    async fn list_order_projections(
        &self,
        context: PortContext,
        request: ListOrderProjectionsRequest,
    ) -> Result<OrderProjectionPage, PortError>;

    async fn read_order_return_projection(
        &self,
        context: PortContext,
        request: ReadOrderReturnProjectionRequest,
    ) -> Result<OrderReturnResponse, PortError>;

    async fn list_order_return_projections(
        &self,
        context: PortContext,
        request: ListOrderReturnProjectionsRequest,
    ) -> Result<OrderReturnProjectionPage, PortError>;

    async fn read_order_change_projection(
        &self,
        context: PortContext,
        request: ReadOrderChangeProjectionRequest,
    ) -> Result<OrderChangeResponse, PortError>;

    async fn list_order_change_projections(
        &self,
        context: PortContext,
        request: ListOrderChangeProjectionsRequest,
    ) -> Result<OrderChangeProjectionPage, PortError>;
}

/// Maximum number of distinct saved Order lines in one inventory-binding read.
pub const MAX_ORDER_LINE_INVENTORY_BINDINGS: usize = 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadOrderLineInventoryBindingsRequest {
    pub order_id: Uuid,
    pub order_line_item_ids: Vec<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrderLineInventoryBinding {
    pub order_line_item_id: Uuid,
    /// Null explicitly means SKU-less. Omitting this field is an incomplete owner reply.
    #[serde(deserialize_with = "deserialize_saved_variant_id")]
    pub variant_id: Option<Uuid>,
    pub quantity: i32,
}

fn deserialize_saved_variant_id<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Uuid>, D::Error> {
    // A custom deserializer makes field presence mandatory while retaining explicit null.
    // Serde's ordinary Option default would otherwise silently turn omission into SKU-less.
    Option::<Uuid>::deserialize(deserializer)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrderLineInventoryBindingsSnapshot {
    pub tenant_id: Uuid,
    pub order_id: Uuid,
    pub items: Vec<OrderLineInventoryBinding>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadOrderProjectionRequest {
    pub order_id: Uuid,
    pub tenant_default_locale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ListOrderProjectionsRequest {
    pub page: u64,
    pub per_page: u64,
    pub status: Option<String>,
    pub customer_id: Option<Uuid>,
    pub tenant_default_locale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrderProjectionPage {
    pub items: Vec<OrderResponse>,
    pub total: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadOrderReturnProjectionRequest {
    pub return_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ListOrderReturnProjectionsRequest {
    pub page: u64,
    pub per_page: u64,
    pub order_id: Option<Uuid>,
    pub status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrderReturnProjectionPage {
    pub items: Vec<OrderReturnResponse>,
    pub total: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadOrderChangeProjectionRequest {
    pub change_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ListOrderChangeProjectionsRequest {
    pub page: u64,
    pub per_page: u64,
    pub order_id: Option<Uuid>,
    pub status: Option<String>,
    pub change_type: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrderChangeProjectionPage {
    pub items: Vec<OrderChangeResponse>,
    pub total: u64,
}

/// Explicitly withheld capability. It never constructs or consults an Order owner.
#[derive(Debug, Default, Clone, Copy)]
pub struct UnavailableOrderReadPort;

fn order_read_unavailable() -> PortError {
    PortError::unavailable(
        "order.read_port_unavailable",
        "selected Order read capability is unavailable",
    )
}

#[async_trait]
impl OrderReadPort for UnavailableOrderReadPort {
    async fn read_order_line_inventory_bindings(
        &self,
        _: PortContext,
        _: ReadOrderLineInventoryBindingsRequest,
    ) -> Result<OrderLineInventoryBindingsSnapshot, PortError> {
        Err(order_read_unavailable())
    }
    async fn read_order_projection(
        &self,
        _: PortContext,
        _: ReadOrderProjectionRequest,
    ) -> Result<OrderResponse, PortError> {
        Err(order_read_unavailable())
    }
    async fn list_order_projections(
        &self,
        _: PortContext,
        _: ListOrderProjectionsRequest,
    ) -> Result<OrderProjectionPage, PortError> {
        Err(order_read_unavailable())
    }
    async fn read_order_return_projection(
        &self,
        _: PortContext,
        _: ReadOrderReturnProjectionRequest,
    ) -> Result<OrderReturnResponse, PortError> {
        Err(order_read_unavailable())
    }
    async fn list_order_return_projections(
        &self,
        _: PortContext,
        _: ListOrderReturnProjectionsRequest,
    ) -> Result<OrderReturnProjectionPage, PortError> {
        Err(order_read_unavailable())
    }
    async fn read_order_change_projection(
        &self,
        _: PortContext,
        _: ReadOrderChangeProjectionRequest,
    ) -> Result<OrderChangeResponse, PortError> {
        Err(order_read_unavailable())
    }
    async fn list_order_change_projections(
        &self,
        _: PortContext,
        _: ListOrderChangeProjectionsRequest,
    ) -> Result<OrderChangeProjectionPage, PortError> {
        Err(order_read_unavailable())
    }
}

fn unverified_order_projection() -> PortError {
    PortError::invariant_violation(
        "order.read_projection_unverified",
        "Order projection does not match the requested scope",
    )
}

fn validate_order_row(tenant_id: Uuid, item: &OrderResponse) -> bool {
    !tenant_id.is_nil()
        && item.tenant_id == tenant_id
        && !item.id.is_nil()
        && item.status_kind() != OrderStatusKind::Unknown
        && item
            .line_items
            .iter()
            .all(|line| line.order_id == item.id && !line.id.is_nil())
        && item
            .adjustments
            .iter()
            .all(|adjustment| adjustment.order_id == item.id && !adjustment.id.is_nil())
        && item
            .tax_lines
            .iter()
            .all(|tax| tax.order_id == item.id && !tax.id.is_nil())
}

fn validate_return_row(tenant_id: Uuid, item: &OrderReturnResponse) -> bool {
    !tenant_id.is_nil()
        && item.tenant_id == tenant_id
        && !item.id.is_nil()
        && !item.order_id.is_nil()
        && item.status_kind() != OrderReturnStatusKind::Unknown
        && item.items.iter().all(|line| {
            line.tenant_id == tenant_id
                && line.return_id == item.id
                && line.order_id == item.order_id
                && !line.id.is_nil()
                && !line.line_item_id.is_nil()
        })
}

fn validate_change_row(tenant_id: Uuid, item: &OrderChangeResponse) -> bool {
    !tenant_id.is_nil()
        && item.tenant_id == tenant_id
        && !item.id.is_nil()
        && !item.order_id.is_nil()
        && item.status_kind() != OrderChangeStatusKind::Unknown
}

fn verify(ok: bool) -> Result<(), PortError> {
    if ok {
        Ok(())
    } else {
        Err(unverified_order_projection())
    }
}

fn status_matches(filter: Option<&str>, actual: &str) -> bool {
    filter
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .is_none_or(|value| actual.eq_ignore_ascii_case(value))
}

fn change_type_matches(filter: Option<&str>, actual: &str) -> bool {
    filter
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .is_none_or(|value| actual == value.to_ascii_lowercase().replace('-', "_"))
}

/// Native order listing clamps pagination. A selected result must never
/// exceed the bounded page or claim impossible total cardinality. Duplicate
/// identities are never a page. Do not infer a second query for missing rows.
fn validate_page_ids(
    page: u64,
    per_page: u64,
    total: u64,
    ids: impl Iterator<Item = Uuid>,
) -> bool {
    let per_page = per_page.clamp(1, 100);
    let offset = page.max(1).saturating_sub(1).saturating_mul(per_page);
    let maximum = per_page.min(total.saturating_sub(offset));
    let mut seen = std::collections::BTreeSet::new();
    for id in ids {
        if id.is_nil() || seen.len() as u64 >= maximum || !seen.insert(id) {
            return false;
        }
    }
    true
}

/// Exact identity and nested owner scope proof, shared by producer and consumer.
pub fn validate_order_projection_response(
    tenant_id: Uuid,
    request: &ReadOrderProjectionRequest,
    response: &OrderResponse,
) -> Result<(), PortError> {
    verify(response.id == request.order_id && validate_order_row(tenant_id, response))
}

pub fn validate_order_projection_page(
    tenant_id: Uuid,
    request: &ListOrderProjectionsRequest,
    response: &OrderProjectionPage,
) -> Result<(), PortError> {
    verify(
        !tenant_id.is_nil()
            && validate_page_ids(
                request.page,
                request.per_page,
                response.total,
                response.items.iter().map(|item| item.id),
            )
            && response.items.iter().all(|item| {
                validate_order_row(tenant_id, item)
                    && request
                        .customer_id
                        .is_none_or(|customer| item.customer_id == Some(customer))
                    && status_matches(request.status.as_deref(), &item.status)
            }),
    )
}

pub fn validate_order_return_projection_response(
    tenant_id: Uuid,
    request: &ReadOrderReturnProjectionRequest,
    response: &OrderReturnResponse,
) -> Result<(), PortError> {
    verify(response.id == request.return_id && validate_return_row(tenant_id, response))
}

pub fn validate_order_return_projection_page(
    tenant_id: Uuid,
    request: &ListOrderReturnProjectionsRequest,
    response: &OrderReturnProjectionPage,
) -> Result<(), PortError> {
    verify(
        !tenant_id.is_nil()
            && validate_page_ids(
                request.page,
                request.per_page,
                response.total,
                response.items.iter().map(|item| item.id),
            )
            && response.items.iter().all(|item| {
                validate_return_row(tenant_id, item)
                    && request.order_id.is_none_or(|order| item.order_id == order)
                    && status_matches(request.status.as_deref(), &item.status)
            }),
    )
}

pub fn validate_order_change_projection_response(
    tenant_id: Uuid,
    request: &ReadOrderChangeProjectionRequest,
    response: &OrderChangeResponse,
) -> Result<(), PortError> {
    verify(response.id == request.change_id && validate_change_row(tenant_id, response))
}

pub fn validate_order_change_projection_page(
    tenant_id: Uuid,
    request: &ListOrderChangeProjectionsRequest,
    response: &OrderChangeProjectionPage,
) -> Result<(), PortError> {
    verify(
        !tenant_id.is_nil()
            && validate_page_ids(
                request.page,
                request.per_page,
                response.total,
                response.items.iter().map(|item| item.id),
            )
            && response.items.iter().all(|item| {
                validate_change_row(tenant_id, item)
                    && request.order_id.is_none_or(|order| item.order_id == order)
                    && status_matches(request.status.as_deref(), &item.status)
                    && change_type_matches(request.change_type.as_deref(), &item.change_type)
            }),
    )
}

#[cfg(test)]
mod projection_tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn change_page_requires_exact_tenant_filter_and_unique_bounded_ids() {
        let tenant_id = Uuid::new_v4();
        let order_id = Uuid::new_v4();
        let now = Utc::now();
        let response = OrderChangeResponse {
            id: Uuid::new_v4(),
            tenant_id,
            order_id,
            created_by: Uuid::new_v4(),
            change_type: "custom_change".into(),
            status: "pending".into(),
            description: None,
            preview: serde_json::json!({}),
            metadata: serde_json::json!({}),
            created_at: now,
            updated_at: now,
            applied_at: None,
            cancelled_at: None,
        };
        let request = ListOrderChangeProjectionsRequest {
            page: 1,
            per_page: 2,
            order_id: Some(order_id),
            status: Some(" PENDING ".into()),
            change_type: Some(" Custom-Change ".into()),
        };
        let page = |items, total| OrderChangeProjectionPage { items, total };
        validate_order_change_projection_page(
            tenant_id,
            &request,
            &page(vec![response.clone()], 1),
        )
        .unwrap();
        for bad in [
            page(vec![response.clone(), response.clone()], 2),
            page(vec![response.clone()], 0),
            page(
                vec![OrderChangeResponse {
                    tenant_id: Uuid::new_v4(),
                    ..response.clone()
                }],
                1,
            ),
            page(
                vec![OrderChangeResponse {
                    order_id: Uuid::new_v4(),
                    ..response.clone()
                }],
                1,
            ),
            page(
                vec![OrderChangeResponse {
                    change_type: "exchange".into(),
                    ..response.clone()
                }],
                1,
            ),
            page(
                vec![OrderChangeResponse {
                    status: "applied".into(),
                    ..response.clone()
                }],
                1,
            ),
        ] {
            assert_eq!(
                validate_order_change_projection_page(tenant_id, &request, &bad)
                    .unwrap_err()
                    .code,
                "order.read_projection_unverified"
            );
        }
        assert!(
            validate_order_change_projection_response(
                tenant_id,
                &ReadOrderChangeProjectionRequest {
                    change_id: Uuid::new_v4()
                },
                &response
            )
            .is_err()
        );
    }
}
