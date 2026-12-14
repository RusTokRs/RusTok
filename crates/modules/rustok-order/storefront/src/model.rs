use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorefrontOrderLineItem {
    pub id: String,
    pub product_id: Option<String>,
    pub variant_id: Option<String>,
    pub sku: Option<String>,
    pub title: String,
    pub quantity: i32,
    pub unit_price: String,
    pub total_price: String,
    pub currency_code: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorefrontOrderAdjustment {
    pub id: String,
    pub line_item_id: Option<String>,
    pub source_type: String,
    pub source_id: Option<String>,
    pub amount: String,
    pub currency_code: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorefrontCustomerAddress {
    pub full_name: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub country_code: Option<String>,
    pub city: Option<String>,
    pub street_address: Option<String>,
    pub postal_code: Option<String>,
    pub notes: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorefrontOrder {
    pub id: String,
    pub status: String,
    pub currency_code: String,
    pub subtotal_amount: String,
    pub adjustment_total: String,
    pub shipping_total: String,
    pub total_amount: String,
    pub tax_total: String,
    pub tax_included: bool,
    pub metadata: String,
    pub payment_id: Option<String>,
    pub payment_method: Option<String>,
    pub tracking_number: Option<String>,
    pub carrier: Option<String>,
    pub cancellation_reason: Option<String>,
    pub delivered_signature: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub confirmed_at: Option<String>,
    pub paid_at: Option<String>,
    pub shipped_at: Option<String>,
    pub delivered_at: Option<String>,
    pub cancelled_at: Option<String>,
    pub line_items: Vec<StorefrontOrderLineItem>,
    pub adjustments: Vec<StorefrontOrderAdjustment>,
}

impl StorefrontOrder {
    pub fn parse_delivery_address(&self) -> Option<StorefrontCustomerAddress> {
        if self.metadata.trim().is_empty() {
            return None;
        }

        #[derive(Default, Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Contact {
            full_name: Option<String>,
            email: Option<String>,
            phone: Option<String>,
        }

        #[derive(Default, Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Shipping {
            country_code: Option<String>,
            city: Option<String>,
            street_address: Option<String>,
            postal_code: Option<String>,
            notes: Option<String>,
        }

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct RawMetadata {
            customer: Option<Contact>,
            shipping_address: Option<Shipping>,
            #[serde(flatten)]
            legacy_contact: Contact,
            #[serde(flatten)]
            legacy_shipping: Shipping,
        }

        fn field(current: Option<String>, legacy: Option<String>) -> Option<String> {
            current
                .filter(|value| !value.trim().is_empty())
                .or_else(|| legacy.filter(|value| !value.trim().is_empty()))
        }

        let parsed: RawMetadata = serde_json::from_str(&self.metadata).ok()?;
        let contact = parsed.customer.unwrap_or_default();
        let shipping = parsed.shipping_address.unwrap_or_default();
        Some(StorefrontCustomerAddress {
            full_name: field(contact.full_name, parsed.legacy_contact.full_name),
            email: field(contact.email, parsed.legacy_contact.email),
            phone: field(contact.phone, parsed.legacy_contact.phone),
            country_code: field(shipping.country_code, parsed.legacy_shipping.country_code),
            city: field(shipping.city, parsed.legacy_shipping.city),
            street_address: field(shipping.street_address, parsed.legacy_shipping.street_address),
            postal_code: field(shipping.postal_code, parsed.legacy_shipping.postal_code),
            notes: field(shipping.notes, parsed.legacy_shipping.notes),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorefrontOrdersResponse {
    pub items: Vec<StorefrontOrder>,
    pub total: u64,
    pub page: u64,
    pub per_page: u64,
    pub has_next: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_delivery_address_from_metadata() {
        let order = StorefrontOrder {
            id: "ord-1".into(),
            status: "PROCESSING".into(),
            currency_code: "RUB".into(),
            subtotal_amount: "1500.00".into(),
            adjustment_total: "0".into(),
            shipping_total: "300.00".into(),
            total_amount: "1800.00".into(),
            tax_total: "0".into(),
            tax_included: false,
            metadata: serde_json::json!({
                "fullName": "Иван Иванов",
                "phone": "+7 999 123-45-67",
                "city": "Москва",
                "streetAddress": "ул. Тверская, д. 1",
                "postalCode": "125009",
            })
            .to_string(),
            payment_id: None,
            payment_method: Some("card".into()),
            tracking_number: Some("TRK123456".into()),
            carrier: Some("CDEK".into()),
            cancellation_reason: None,
            delivered_signature: None,
            created_at: "2026-10-04T12:00:00Z".into(),
            updated_at: "2026-10-04T12:00:00Z".into(),
            confirmed_at: None,
            paid_at: None,
            shipped_at: None,
            delivered_at: None,
            cancelled_at: None,
            line_items: vec![],
            adjustments: vec![],
        };

        let addr = order.parse_delivery_address().expect("address parsed");
        assert_eq!(addr.full_name.as_deref(), Some("Иван Иванов"));
        assert_eq!(addr.phone.as_deref(), Some("+7 999 123-45-67"));
        assert_eq!(addr.city.as_deref(), Some("Москва"));
        assert_eq!(addr.street_address.as_deref(), Some("ул. Тверская, д. 1"));
        assert_eq!(addr.postal_code.as_deref(), Some("125009"));
    }

    #[test]
    fn handles_empty_or_invalid_metadata() {
        let order = StorefrontOrder {
            id: "ord-2".into(),
            status: "PENDING".into(),
            currency_code: "USD".into(),
            subtotal_amount: "10.00".into(),
            adjustment_total: "0".into(),
            shipping_total: "0".into(),
            total_amount: "10.00".into(),
            tax_total: "0".into(),
            tax_included: false,
            metadata: "not valid json".into(),
            payment_id: None,
            payment_method: None,
            tracking_number: None,
            carrier: None,
            cancellation_reason: None,
            delivered_signature: None,
            created_at: "2026-10-04T12:00:00Z".into(),
            updated_at: "2026-10-04T12:00:00Z".into(),
            confirmed_at: None,
            paid_at: None,
            shipped_at: None,
            delivered_at: None,
            cancelled_at: None,
            line_items: vec![],
            adjustments: vec![],
        };

        assert!(order.parse_delivery_address().is_none());
    }
}
