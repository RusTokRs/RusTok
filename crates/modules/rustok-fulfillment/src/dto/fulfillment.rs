use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, Default, ToSchema)]
pub struct ListFulfillmentsInput {
    pub page: u64,
    pub per_page: u64,
    pub status: Option<String>,
    pub order_id: Option<Uuid>,
    pub customer_id: Option<Uuid>,
}

#[cfg(test)]
use rustok_fulfillment_ports::{
    CancelFulfillmentInput, DeliverFulfillmentInput, ReshipFulfillmentInput, ShipFulfillmentInput,
};
#[cfg(test)]
use validator::Validate;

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
