mod graphql_adapter;
mod graphql_error_safety;
mod native_server_adapter;

use std::fmt::{Display, Formatter};

use rustok_ui_core::normalize_required_ui_text;
use rustok_ui_transport::{UiTransportError, UiTransportPath, execute_selected_transport};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckoutCompletionCommandMetadata {
    pub source_module: String,
    pub source_surface: String,
    pub command: String,
    pub owner_module: String,
    pub create_fulfillment: bool,
}

impl CheckoutCompletionCommandMetadata {
    pub fn storefront_complete() -> Self {
        Self {
            source_module: "rustok-commerce".into(),
            source_surface: "storefront_checkout_workspace".into(),
            command: "complete_checkout".into(),
            owner_module: "rustok-order".into(),
            create_fulfillment: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompleteCheckoutRequest {
    pub cart_id: String,
    pub idempotency_key: String,
    pub metadata: CheckoutCompletionCommandMetadata,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<crate::checkout_details::CheckoutDetails>,
}

impl CompleteCheckoutRequest {
    pub(super) fn owner_metadata(
        &self,
    ) -> Result<serde_json::Value, CheckoutCompletionTransportError> {
        let mut metadata = serde_json::json!({
            "source_module": self.metadata.source_module,
            "source_surface": self.metadata.source_surface,
            "command": self.metadata.command,
            "owner_module": self.metadata.owner_module,
            "create_fulfillment": self.metadata.create_fulfillment,
        });
        if let Some(details) = &self.details {
            let invalid = || {
                CheckoutCompletionTransportError::Validation("Checkout details are invalid".into())
            };
            let details = details.normalized().ok_or_else(invalid)?;
            if let serde_json::Value::Object(fields) =
                serde_json::to_value(details).map_err(|_| invalid())?
            {
                for (key, value) in fields {
                    metadata[key] = value;
                }
            }
        }
        Ok(metadata)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckoutAdjustment {
    pub id: String,
    pub line_item_id: Option<String>,
    pub source_type: String,
    pub source_id: Option<String>,
    pub scope: Option<String>,
    pub amount: String,
    pub currency_code: String,
    pub metadata: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckoutCompletion {
    pub order_id: String,
    pub order_status: String,
    pub currency_code: String,
    pub shipping_total: String,
    pub adjustment_total: String,
    pub total_amount: String,
    pub adjustments: Vec<CheckoutAdjustment>,
    pub payment_collection_id: String,
    pub payment_collection_status: String,
    pub fulfillment_count: u64,
    pub context_locale: String,
    pub context_currency_code: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CheckoutCompletionTransportError {
    Graphql(String),
    ServerFn(String),
    Validation(String),
}

impl CheckoutCompletionTransportError {
    pub fn message(&self) -> &str {
        match self {
            Self::Graphql(message) | Self::ServerFn(message) | Self::Validation(message) => message,
        }
    }
}

impl Display for CheckoutCompletionTransportError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.message())
    }
}

impl std::error::Error for CheckoutCompletionTransportError {}

pub async fn complete_checkout(
    request: CompleteCheckoutRequest,
) -> Result<CheckoutCompletion, UiTransportError> {
    let native_request = request.clone();
    execute_selected_transport(
        "order",
        selected_transport_path(),
        move || native_server_adapter::complete_checkout(native_request),
        move || async move {
            let context = graphql_error_safety::GraphqlCallContext::new(&request);
            graphql_adapter::complete_checkout(request)
                .await
                .map_err(|error| context.map_error(error))
        },
    )
    .await
}

pub async fn fetch_order(
    order_id: String,
    token: Option<String>,
    tenant: Option<String>,
) -> Result<Option<crate::model::StorefrontOrder>, UiTransportError> {
    let native_id = order_id.clone();
    let graphql_id = order_id;
    execute_selected_transport(
        "order",
        selected_transport_path(),
        move || native_server_adapter::fetch_order(native_id),
        move || async move { graphql_adapter::fetch_storefront_order(graphql_id, token, tenant).await },
    )
    .await
}

pub async fn fetch_orders(
    page: Option<u64>,
    per_page: Option<u64>,
    status: Option<String>,
    token: Option<String>,
    tenant: Option<String>,
) -> Result<crate::model::StorefrontOrdersResponse, UiTransportError> {
    let native_status = status.clone();
    let graphql_status = status;
    execute_selected_transport(
        "order",
        selected_transport_path(),
        move || native_server_adapter::fetch_orders(page, per_page, native_status),
        move || async move {
            graphql_adapter::fetch_storefront_orders(page, per_page, graphql_status, token, tenant)
                .await
        },
    )
    .await
}

fn selected_transport_path() -> UiTransportPath {
    #[cfg(any(feature = "ssr", feature = "hydrate"))]
    {
        UiTransportPath::NativeServer
    }
    #[cfg(not(any(feature = "ssr", feature = "hydrate")))]
    {
        UiTransportPath::Graphql
    }
}

pub fn build_complete_checkout_request(cart_id: String) -> CompleteCheckoutRequest {
    CompleteCheckoutRequest {
        cart_id: normalize_required_ui_text(cart_id),
        idempotency_key: format!("storefront-checkout:{}", uuid::Uuid::new_v4()),
        metadata: CheckoutCompletionCommandMetadata::storefront_complete(),
        details: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_request_trims_cart_id_and_creates_stable_key() {
        let request = build_complete_checkout_request(" cart-1 ".into());
        let replay = request.clone();
        assert_eq!(request.cart_id, "cart-1");
        assert!(request.idempotency_key.starts_with("storefront-checkout:"));
        assert_eq!(request.idempotency_key, replay.idempotency_key);
    }

    #[test]
    fn complete_request_carries_order_owned_command_metadata() {
        let request = build_complete_checkout_request("cart-1".into());
        assert_eq!(request.metadata.owner_module, "rustok-order");
        assert_eq!(request.metadata.command, "complete_checkout");
        assert!(request.metadata.create_fulfillment);
    }

    #[test]
    #[cfg(not(any(feature = "ssr", feature = "hydrate")))]
    fn default_test_profile_uses_graphql_transport_without_native_fallback() {
        assert_eq!(selected_transport_path(), UiTransportPath::Graphql);
    }

    #[test]
    #[cfg(any(feature = "ssr", feature = "hydrate"))]
    fn ssr_test_profile_uses_native_server_transport() {
        assert_eq!(selected_transport_path(), UiTransportPath::NativeServer);
    }
}
