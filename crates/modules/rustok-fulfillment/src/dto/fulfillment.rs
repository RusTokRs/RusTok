use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;
use uuid::Uuid;
use validator::{Validate, ValidationError};

fn validate_non_blank_text(value: &str) -> Result<(), ValidationError> {
    if value.trim().is_empty() {
        return Err(ValidationError::new("not_blank"));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, ToSchema)]
pub struct ListFulfillmentsInput {
    pub page: u64,
    pub per_page: u64,
    pub status: Option<String>,
    pub order_id: Option<Uuid>,
    pub customer_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct CreateFulfillmentInput {
    pub order_id: Uuid,
    pub shipping_option_id: Option<Uuid>,
    pub customer_id: Option<Uuid>,
    #[validate(length(max = 100))]
    pub carrier: Option<String>,
    #[validate(length(max = 100))]
    pub tracking_number: Option<String>,
    pub items: Option<Vec<CreateFulfillmentItemInput>>,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct CreateFulfillmentItemInput {
    pub order_line_item_id: Uuid,
    #[validate(range(min = 1))]
    pub quantity: i32,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct FulfillmentItemQuantityInput {
    pub fulfillment_item_id: Uuid,
    #[validate(range(min = 1))]
    pub quantity: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct ShipFulfillmentInput {
    #[validate(length(min = 1, max = 100))]
    #[validate(custom(function = "validate_non_blank_text"))]
    pub carrier: String,
    #[validate(length(min = 1, max = 100))]
    #[validate(custom(function = "validate_non_blank_text"))]
    pub tracking_number: String,
    pub items: Option<Vec<FulfillmentItemQuantityInput>>,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct DeliverFulfillmentInput {
    #[validate(length(max = 255))]
    pub delivered_note: Option<String>,
    pub items: Option<Vec<FulfillmentItemQuantityInput>>,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ReopenFulfillmentInput {
    pub items: Option<Vec<FulfillmentItemQuantityInput>>,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct ReshipFulfillmentInput {
    #[validate(length(min = 1, max = 100))]
    #[validate(custom(function = "validate_non_blank_text"))]
    pub carrier: String,
    #[validate(length(min = 1, max = 100))]
    #[validate(custom(function = "validate_non_blank_text"))]
    pub tracking_number: String,
    pub items: Option<Vec<FulfillmentItemQuantityInput>>,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct CancelFulfillmentInput {
    #[validate(length(max = 500))]
    pub reason: Option<String>,
    pub metadata: Value,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn delivery_and_cancellation_text_respect_persisted_column_limits() {
        let oversized_note = DeliverFulfillmentInput {
            delivered_note: Some("x".repeat(256)),
            items: None,
            metadata: serde_json::json!({}),
        };
        assert!(oversized_note.validate().is_err());

        let oversized_reason = CancelFulfillmentInput {
            reason: Some("x".repeat(501)),
            metadata: serde_json::json!({}),
        };
        assert!(oversized_reason.validate().is_err());

        let boundary_note = DeliverFulfillmentInput {
            delivered_note: Some("x".repeat(255)),
            items: None,
            metadata: serde_json::json!({}),
        };
        assert!(boundary_note.validate().is_ok());

        let boundary_reason = CancelFulfillmentInput {
            reason: Some("x".repeat(500)),
            metadata: serde_json::json!({}),
        };
        assert!(boundary_reason.validate().is_ok());
    }

    #[test]
    fn shipment_identifiers_reject_whitespace_only_values() {
        let ship = ShipFulfillmentInput {
            carrier: "   ".to_string(),
            tracking_number: "TRACK-1".to_string(),
            items: None,
            metadata: json!({}),
        };
        assert!(ship.validate().is_err());

        let ship = ShipFulfillmentInput {
            carrier: "DHL".to_string(),
            tracking_number: "\t\n".to_string(),
            items: None,
            metadata: json!({}),
        };
        assert!(ship.validate().is_err());

        let reship = ReshipFulfillmentInput {
            carrier: " ".to_string(),
            tracking_number: "TRACK-2".to_string(),
            items: None,
            metadata: json!({}),
        };
        assert!(reship.validate().is_err());

        let reship = ReshipFulfillmentInput {
            carrier: "UPS".to_string(),
            tracking_number: "\r\t".to_string(),
            items: None,
            metadata: json!({}),
        };
        assert!(reship.validate().is_err());
    }
}
