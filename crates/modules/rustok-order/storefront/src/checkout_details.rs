//! Checkout contact and destination facts carried into the Order owner's command.

use serde::{Deserialize, Serialize};

#[derive(Clone, Default)]
pub struct CheckoutDetailsDraft {
    pub full_name: String,
    pub email: String,
    pub phone: String,
    pub city: String,
    pub street_address: String,
    pub postal_code: String,
    pub notes: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutDetails {
    customer: CheckoutCustomer,
    #[serde(skip_serializing_if = "Option::is_none")]
    shipping_address: Option<CheckoutShippingAddress>,
    #[serde(skip_serializing_if = "Option::is_none")]
    notes: Option<String>,
}

impl std::fmt::Debug for CheckoutDetails {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("CheckoutDetails { redacted }")
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckoutCustomer {
    full_name: String,
    email: String,
    phone: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckoutShippingAddress {
    country_code: String,
    city: String,
    street_address: String,
    postal_code: String,
}

fn bounded(value: &str, max: usize) -> Option<String> {
    let value = value.trim();
    (value.chars().count() <= max && !value.chars().any(char::is_control)).then(|| value.to_owned())
}

fn required(value: &str, max: usize) -> Option<String> {
    bounded(value, max).filter(|value| !value.is_empty())
}

impl CheckoutDetailsDraft {
    pub fn prepare(
        &self,
        country: Option<&str>,
        requires_shipping: bool,
    ) -> Option<CheckoutDetails> {
        let email = required(&self.email, 254)?;
        let (local, domain) = email.split_once('@')?;
        if local.is_empty()
            || domain.is_empty()
            || domain.contains('@')
            || email.chars().any(char::is_whitespace)
        {
            return None;
        }
        let customer = CheckoutCustomer {
            full_name: required(&self.full_name, 120)?,
            email,
            phone: required(&self.phone, 64)?,
        };
        let shipping_address = if requires_shipping {
            let country_code = required(country?, 2)?;
            if country_code.len() != 2
                || !country_code.bytes().all(|byte| byte.is_ascii_uppercase())
            {
                return None;
            }
            Some(CheckoutShippingAddress {
                country_code,
                city: required(&self.city, 100)?,
                street_address: required(&self.street_address, 200)?,
                postal_code: bounded(&self.postal_code, 24)?,
            })
        } else {
            None
        };
        let notes = bounded(&self.notes, 500)?;
        Some(CheckoutDetails {
            customer,
            shipping_address,
            notes: (!notes.is_empty()).then_some(notes),
        })
    }
}

impl CheckoutDetails {
    /// Validate again at the transport boundary before forwarding author-entered data.
    pub(super) fn normalized(&self) -> Option<Self> {
        let address = self.shipping_address.as_ref();
        CheckoutDetailsDraft {
            full_name: self.customer.full_name.clone(),
            email: self.customer.email.clone(),
            phone: self.customer.phone.clone(),
            city: address.map_or_else(String::new, |value| value.city.clone()),
            street_address: address.map_or_else(String::new, |value| value.street_address.clone()),
            postal_code: address.map_or_else(String::new, |value| value.postal_code.clone()),
            notes: self.notes.clone().unwrap_or_default(),
        }
        .prepare(
            address.map(|value| value.country_code.as_str()),
            address.is_some(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contact_details_are_required_and_address_depends_on_shipping() {
        let mut draft = CheckoutDetailsDraft {
            full_name: " Buyer ".into(),
            email: " buyer@example.test ".into(),
            phone: " +1 234 567 ".into(),
            ..Default::default()
        };
        assert!(draft.prepare(Some("US"), true).is_none());
        let digital = serde_json::to_value(draft.prepare(None, false).unwrap()).unwrap();
        assert_eq!(digital["customer"]["fullName"], "Buyer");
        assert!(digital.get("shippingAddress").is_none());

        draft.city = " Boston ".into();
        draft.street_address = " 123 Main Street ".into();
        assert!(draft.prepare(Some("us"), true).is_none());
        let shipped = serde_json::to_value(draft.prepare(Some("US"), true).unwrap()).unwrap();
        assert_eq!(shipped["shippingAddress"]["countryCode"], "US");
        assert_eq!(
            shipped["shippingAddress"]["streetAddress"],
            "123 Main Street"
        );

        draft.email = "bad@@example.test".into();
        assert!(draft.prepare(Some("US"), true).is_none());
    }
}
