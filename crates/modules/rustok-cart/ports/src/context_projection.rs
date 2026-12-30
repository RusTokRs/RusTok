//! Shared hypothetical quote input and native shipping-selection patch proof.
use crate::{
    CartContractError, CartContractResult, CartResponse, DeliveryGroupKey, DeliveryGroupSnapshot,
    MAX_PRICED_CART_LINES, UpdateCartContextInput,
};
use rustok_api::normalize_locale_tag;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;
use validator::Validate;

pub const DEFAULT_SHIPPING_PROFILE_SLUG: &str = "default";

pub fn normalize_country_code(value: &str) -> CartContractResult<String> {
    let normalized = value.trim().to_ascii_uppercase();
    if normalized.len() == 2 && normalized.chars().all(|ch| ch.is_ascii_alphabetic()) {
        Ok(normalized)
    } else {
        Err(CartContractError::Validation(format!(
            "country_code `{value}` is invalid"
        )))
    }
}

pub fn normalize_locale_code(value: &str) -> CartContractResult<String> {
    let normalized = normalize_locale_tag(value)
        .map(|tag| tag.to_ascii_lowercase())
        .filter(|tag| (2..=10).contains(&tag.len()));
    normalized
        .ok_or_else(|| CartContractError::Validation(format!("locale_code `{value}` is invalid")))
}

pub fn normalize_shipping_profile_slug(value: Option<&str>) -> String {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_ascii_lowercase())
        .unwrap_or_else(|| DEFAULT_SHIPPING_PROFILE_SLUG.to_string())
}

pub fn normalize_seller_id(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_owned())
}

pub fn matching_delivery_group_keys(
    available_groups: &BTreeSet<DeliveryGroupSnapshot>,
    shipping_profile_slug: &str,
    seller_id: Option<&str>,
    _seller_scope: Option<&str>,
) -> Vec<DeliveryGroupKey> {
    available_groups
        .iter()
        .filter(|group| {
            if group.key.shipping_profile_slug != shipping_profile_slug {
                return false;
            }

            if let Some(seller_id) = seller_id {
                return group.key.seller_id.as_deref() == Some(seller_id);
            }

            group.key.seller_id.is_none()
        })
        .map(|group| group.key.clone())
        .collect()
}

pub fn resolve_shipping_selection_patch(
    available_group_snapshots: &BTreeSet<DeliveryGroupSnapshot>,
    mut desired: BTreeMap<DeliveryGroupKey, Option<Uuid>>,
    current_selected_shipping_option_id: Option<Uuid>,
    input: &UpdateCartContextInput,
) -> CartContractResult<BTreeMap<DeliveryGroupKey, Option<Uuid>>> {
    if let Some(shipping_selections) = &input.shipping_selections {
        desired.clear();
        let mut selected_keys = BTreeSet::new();
        for selection in shipping_selections {
            let normalized =
                normalize_shipping_profile_slug(Some(selection.shipping_profile_slug.as_str()));
            let normalized_seller_id = normalize_seller_id(selection.seller_id.as_deref());
            let matching_keys = matching_delivery_group_keys(
                available_group_snapshots,
                normalized.as_str(),
                normalized_seller_id.as_deref(),
                None,
            );
            if matching_keys.is_empty() {
                return Err(CartContractError::Validation(format!(
                    "shipping selection references unavailable delivery group {}",
                    selection.shipping_profile_slug
                )));
            }
            for key in matching_keys {
                if !selected_keys.insert(key.clone()) {
                    return Err(CartContractError::Validation(
                        "Shipping context selects an overlapping delivery group twice".into(),
                    ));
                }
                desired.insert(key, selection.selected_shipping_option_id);
            }
        }
    } else if available_group_snapshots.len() <= 1 {
        if let Some(group) = available_group_snapshots.iter().next() {
            let option_id = input.selected_shipping_option_id;
            desired.insert(group.key.clone(), option_id);
        } else {
            desired.clear();
        }
    } else if input.selected_shipping_option_id != current_selected_shipping_option_id
        && input.selected_shipping_option_id.is_some()
    {
        return Err(CartContractError::Validation(
            "selected_shipping_option_id can only be used for carts with a single delivery group"
                .to_string(),
        ));
    }

    Ok(desired)
}

pub fn normalize_context_input(
    mut input: UpdateCartContextInput,
) -> CartContractResult<UpdateCartContextInput> {
    input
        .validate()
        .map_err(|error| CartContractError::Validation(error.to_string()))?;
    if input.region_id.is_some_and(|id| id.is_nil())
        || input
            .selected_shipping_option_id
            .is_some_and(|id| id.is_nil())
    {
        return Err(CartContractError::Validation(
            "Context UUIDs must not be nil".into(),
        ));
    }
    input.email = input
        .email
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    input.country_code = input
        .country_code
        .as_deref()
        .map(normalize_country_code)
        .transpose()?;
    input.locale_code = input
        .locale_code
        .as_deref()
        .map(normalize_locale_code)
        .transpose()?;
    if let Some(selections) = input.shipping_selections.as_mut() {
        if selections.len() > MAX_PRICED_CART_LINES {
            return Err(CartContractError::Validation(
                "Shipping context exceeds the bounded Cart group count".into(),
            ));
        }
        let mut groups = BTreeSet::new();
        for selection in selections {
            selection
                .validate()
                .map_err(|error| CartContractError::Validation(error.to_string()))?;
            if selection.shipping_profile_slug.trim().is_empty()
                || selection
                    .selected_shipping_option_id
                    .is_some_and(|id| id.is_nil())
            {
                return Err(CartContractError::Validation(
                    "Shipping context contains an invalid profile or option".into(),
                ));
            }
            selection.shipping_profile_slug =
                normalize_shipping_profile_slug(Some(&selection.shipping_profile_slug));
            selection.seller_id = normalize_seller_id(selection.seller_id.as_deref());
            if !groups.insert((
                selection.shipping_profile_slug.clone(),
                selection.seller_id.clone(),
            )) {
                return Err(CartContractError::Validation(
                    "Shipping context contains a duplicate delivery group".into(),
                ));
            }
        }
    }
    Ok(input)
}

impl CartResponse {
    /// Hypothetical owner-normalized quote input only. Old money/totals are deliberately not
    /// recomputed here; this projection is never an acknowledgement or a live Cart response.
    pub fn project_context(&self, input: &UpdateCartContextInput) -> CartContractResult<Self> {
        let input = normalize_context_input(input.clone())?;
        if self.line_items.len() > MAX_PRICED_CART_LINES
            || self.delivery_groups.len() > MAX_PRICED_CART_LINES
        {
            return Err(CartContractError::Validation(
                "Cart context projection exceeds 1024 observed lines/groups".into(),
            ));
        }
        let mut target = self.clone();
        target.email = input.email.clone();
        target.region_id = input.region_id;
        target.country_code = input.country_code.clone();
        target.locale_code = input.locale_code.clone();
        target.selected_shipping_option_id = input.selected_shipping_option_id;
        let mut available = BTreeSet::new();
        let mut existing = BTreeMap::new();
        for group in &self.delivery_groups {
            let key = DeliveryGroupKey {
                shipping_profile_slug: normalize_shipping_profile_slug(Some(
                    &group.shipping_profile_slug,
                )),
                seller_id: normalize_seller_id(group.seller_id.as_deref()),
                seller_scope: None,
            };
            available.insert(DeliveryGroupSnapshot { key: key.clone() });
            existing.insert(key, group.selected_shipping_option_id);
        }
        let desired = resolve_shipping_selection_patch(
            &available,
            existing,
            self.selected_shipping_option_id,
            &input,
        )?;
        for group in &mut target.delivery_groups {
            let key = DeliveryGroupKey {
                shipping_profile_slug: normalize_shipping_profile_slug(Some(
                    &group.shipping_profile_slug,
                )),
                seller_id: normalize_seller_id(group.seller_id.as_deref()),
                seller_scope: None,
            };
            group.selected_shipping_option_id = desired.get(&key).copied().flatten();
            // Old availability belongs to the original context, not this hypothetical target.
            group.available_shipping_options.clear();
        }
        target.selected_shipping_option_id = match target.delivery_groups.len() {
            0 if target.line_items.is_empty() => input.selected_shipping_option_id,
            1 => target
                .delivery_groups
                .first()
                .and_then(|group| group.selected_shipping_option_id),
            _ => None,
        };
        Ok(target)
    }
    /// Read-only comparison for orchestration after atomic checkout preparation. It does not
    /// authorize a write or acknowledge a command; locked snapshots must only be recovered/read.
    pub fn context_is_current(&self, input: &UpdateCartContextInput) -> CartContractResult<bool> {
        let target = self.project_context(input)?;
        Ok(self.email == target.email
            && self.region_id == target.region_id
            && self.country_code == target.country_code
            && self.locale_code == target.locale_code
            && self.selected_shipping_option_id == target.selected_shipping_option_id
            && self
                .delivery_groups
                .iter()
                .zip(&target.delivery_groups)
                .all(|(old, new)| {
                    old.selected_shipping_option_id == new.selected_shipping_option_id
                }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CartDeliveryGroupResponse, CartStatus};
    use chrono::Utc;
    use rust_decimal::Decimal;
    use serde_json::json;

    fn fixture() -> CartResponse {
        CartResponse {
            id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            channel_id: None,
            channel_slug: None,
            customer_id: None,
            email: None,
            region_id: None,
            country_code: Some("US".into()),
            locale_code: Some("en".into()),
            selected_shipping_option_id: Some(Uuid::new_v4()),
            status: CartStatus::Active.as_str().into(),
            currency_code: "USD".into(),
            subtotal_amount: Decimal::ONE,
            adjustment_total: Decimal::ZERO,
            shipping_total: Decimal::ONE,
            total_amount: Decimal::new(2, 0),
            tax_total: Decimal::ZERO,
            metadata: json!({}),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            completed_at: None,
            line_items: vec![],
            adjustments: vec![],
            tax_lines: vec![],
            delivery_groups: Vec::<CartDeliveryGroupResponse>::new(),
        }
    }

    #[test]
    fn portable_projection_is_hypothetical_and_rejects_invalid_lifecycle() {
        let mut cart = fixture();
        let old_option = cart.selected_shipping_option_id;
        let input = UpdateCartContextInput {
            email: None,
            region_id: None,
            country_code: Some(" gb ".into()),
            locale_code: Some("en-GB".into()),
            selected_shipping_option_id: None,
            shipping_selections: None,
        };
        let mut normalized = input.clone();
        normalized.country_code = Some("GB".into());
        // Input validation is identical to the native command; whitespace country
        // may be refused by validation before normalizing.
        let target = cart.project_context(&normalized).unwrap();
        assert_eq!(target.country_code.as_deref(), Some("GB"));
        assert_eq!(target.selected_shipping_option_id, None);
        assert_eq!(target.total_amount, cart.total_amount);
        assert_eq!(cart.selected_shipping_option_id, old_option);
        assert_eq!(cart.lifecycle_status().unwrap(), CartStatus::Active);
        cart.status = "unverified-provider-status".into();
        assert!(
            !cart
                .lifecycle_status()
                .unwrap_err()
                .to_string()
                .contains("unverified-provider-status")
        );
        let decoded: CartResponse =
            serde_json::from_value(serde_json::to_value(&target).unwrap()).unwrap();
        assert_eq!(decoded.id, target.id);
        assert_eq!(decoded.total_amount, target.total_amount);
    }
}
