//! Narrow Product-owned Storefront filter read contract.
use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};

use crate::ProductAttributeFilter;

pub const MAX_ATTRIBUTE_FILTER_VALUE_LENGTH: usize = 512;
pub const MAX_ATTRIBUTE_FILTER_CODE_LENGTH: usize = 128;
pub const MAX_STOREFRONT_FACET_VALUES: usize = 20;
pub const MAX_ATTRIBUTE_FILTER_ENTRIES: usize =
    crate::MAX_ATTRIBUTE_FILTERS * MAX_STOREFRONT_FACET_VALUES;

/// A bounded, normalized selection of canonical dictionary pairs in one Variant scope.
/// Existing product-level filters remain independent. This shape is shared by future
/// owner/transport adapters; deserialization cannot bypass its structural admission.
/// Tenant ownership, schema, visibility and active option admission belong to the owner.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    try_from = "Vec<crate::VariantAxisValueInput>",
    into = "Vec<crate::VariantAxisValueInput>"
)]
pub struct ProductVariantAxisSelection(Vec<crate::VariantAxisValueInput>);

impl TryFrom<Vec<crate::VariantAxisValueInput>> for ProductVariantAxisSelection {
    type Error = PortError;

    fn try_from(mut pairs: Vec<crate::VariantAxisValueInput>) -> Result<Self, Self::Error> {
        if pairs.len() > MAX_ATTRIBUTE_FILTER_ENTRIES
            || pairs
                .iter()
                .any(|pair| pair.attribute_id.is_nil() || pair.option_id.is_nil())
        {
            return Err(Self::invalid());
        }

        pairs.sort_unstable_by_key(|pair| (pair.attribute_id, pair.option_id));
        pairs.dedup();

        let mut axes = 0;
        for choices in pairs.chunk_by(|left, right| left.attribute_id == right.attribute_id) {
            axes += 1;
            if axes > crate::MAX_ATTRIBUTE_FILTERS || choices.len() > MAX_STOREFRONT_FACET_VALUES {
                return Err(Self::invalid());
            }
        }
        Ok(Self(pairs))
    }
}

impl From<ProductVariantAxisSelection> for Vec<crate::VariantAxisValueInput> {
    fn from(selection: ProductVariantAxisSelection) -> Self {
        selection.0
    }
}

impl ProductVariantAxisSelection {
    pub fn pairs(&self) -> &[crate::VariantAxisValueInput] {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Parse decoded repeated `axis` URL parameter values, not an entire URL.
    /// Canonical UUID spelling prevents scope aliases and ambiguous round trips.
    pub fn from_url_values<'a>(
        values: impl IntoIterator<Item = &'a str>,
    ) -> Result<Self, PortError> {
        let mut pairs = Vec::new();
        for value in values {
            if pairs.len() == MAX_ATTRIBUTE_FILTER_ENTRIES || value.len() != 73 {
                return Err(Self::invalid());
            }
            let (attribute, option) = value.split_once(':').ok_or_else(Self::invalid)?;
            let attribute_id = Self::parse_uuid(attribute)?;
            let option_id = Self::parse_uuid(option)?;
            pairs.push(crate::VariantAxisValueInput {
                attribute_id,
                option_id,
            });
        }
        Self::try_from(pairs)
    }

    pub fn url_values(&self) -> Vec<String> {
        self.0
            .iter()
            .map(|pair| format!("{}:{}", pair.attribute_id, pair.option_id))
            .collect()
    }

    /// Self-exclusion for an axis facet only. Root product predicates are not part of
    /// this type and therefore cannot be accidentally removed here.
    pub fn without_axis(&self, attribute_id: uuid::Uuid) -> Self {
        Self(
            self.0
                .iter()
                .filter(|pair| pair.attribute_id != attribute_id)
                .cloned()
                .collect(),
        )
    }

    /// Independent reference predicate for equivalence fixtures. The caller must supply
    /// the actual canonical tuple of ONE already admitted eligible Variant. Configured
    /// but unused choices, detached EAV, hidden variants and unavailable providers are
    /// not valid inputs. This helper does not grant admission or evaluate price/stock.
    pub fn matches_eligible_tuple(&self, tuple: &[crate::VariantAxisValueInput]) -> bool {
        self.0
            .chunk_by(|left, right| left.attribute_id == right.attribute_id)
            .all(|choices| {
                let mut assigned = tuple
                    .iter()
                    .filter(|pair| pair.attribute_id == choices[0].attribute_id);
                let Some(value) = assigned.next() else {
                    return false;
                };
                assigned.next().is_none()
                    && choices
                        .iter()
                        .any(|choice| choice.option_id == value.option_id)
            })
    }

    fn parse_uuid(raw: &str) -> Result<uuid::Uuid, PortError> {
        let id = uuid::Uuid::parse_str(raw).map_err(|_| Self::invalid())?;
        if id.is_nil() || id.to_string() != raw {
            return Err(Self::invalid());
        }
        Ok(id)
    }

    fn invalid() -> PortError {
        PortError::validation(
            "product.storefront_variant_axis_selection_invalid",
            "Use bounded canonical attribute and option UUID pairs for variant axis selection",
        )
    }
}

#[cfg(test)]
mod variant_axis_selection_tests {
    use super::*;
    use crate::VariantAxisValueInput;
    use uuid::Uuid;

    fn pair(attribute: u128, option: u128) -> VariantAxisValueInput {
        VariantAxisValueInput {
            attribute_id: Uuid::from_u128(attribute),
            option_id: Uuid::from_u128(option),
        }
    }

    #[test]
    fn normalized_pairs_round_trip_through_json_and_repeated_url_values() {
        let selection = ProductVariantAxisSelection::try_from(vec![
            pair(2, 21),
            pair(1, 12),
            pair(1, 11),
            pair(1, 12),
        ])
        .unwrap();
        assert_eq!(selection.pairs(), &[pair(1, 11), pair(1, 12), pair(2, 21)]);
        let values = selection.url_values();
        assert_eq!(
            ProductVariantAxisSelection::from_url_values(values.iter().map(String::as_str))
                .unwrap(),
            selection,
        );
        let json = serde_json::to_string(&selection).unwrap();
        assert_eq!(
            serde_json::from_str::<ProductVariantAxisSelection>(&json).unwrap(),
            selection
        );
        assert!(ProductVariantAxisSelection::from_url_values(["red:small"]).is_err());
        assert!(
            ProductVariantAxisSelection::from_url_values([
                "00000000-0000-0000-0000-000000000001:00000000-0000-0000-0000-0000000000AA",
            ])
            .is_err()
        );
        let nil = serde_json::to_string(&vec![pair(0, 1)]).unwrap();
        assert!(serde_json::from_str::<ProductVariantAxisSelection>(&nil).is_err());
    }

    #[test]
    fn raw_entries_axes_and_distinct_options_are_bounded_without_truncation() {
        assert!(
            ProductVariantAxisSelection::try_from(vec![pair(1, 2); MAX_ATTRIBUTE_FILTER_ENTRIES])
                .is_ok()
        );
        assert!(
            ProductVariantAxisSelection::try_from(vec![
                pair(1, 2);
                MAX_ATTRIBUTE_FILTER_ENTRIES + 1
            ])
            .is_err()
        );
        let axes: Vec<_> = (1..=crate::MAX_ATTRIBUTE_FILTERS as u128 + 1)
            .map(|attribute| pair(attribute, 100))
            .collect();
        assert!(ProductVariantAxisSelection::try_from(axes).is_err());
        let options: Vec<_> = (1..=MAX_STOREFRONT_FACET_VALUES as u128 + 1)
            .map(|option| pair(1, option))
            .collect();
        assert!(ProductVariantAxisSelection::try_from(options).is_err());
        let value = format!("{}:{}", Uuid::from_u128(1), Uuid::from_u128(2));
        assert!(
            ProductVariantAxisSelection::from_url_values(std::iter::repeat_n(
                value.as_str(),
                MAX_ATTRIBUTE_FILTER_ENTRIES + 1
            ))
            .is_err()
        );
    }

    #[test]
    fn full_axis_and_option_budget_round_trips_without_losing_choices() {
        let pairs: Vec<_> = (0..crate::MAX_ATTRIBUTE_FILTERS)
            .flat_map(|axis| {
                (1..=MAX_STOREFRONT_FACET_VALUES).map(move |option| {
                    pair(
                        (axis + 1) as u128,
                        (axis * MAX_STOREFRONT_FACET_VALUES + option) as u128,
                    )
                })
            })
            .collect();
        let selection = ProductVariantAxisSelection::try_from(pairs).unwrap();
        let values = selection.url_values();
        assert_eq!(values.len(), MAX_ATTRIBUTE_FILTER_ENTRIES);
        assert_eq!(
            ProductVariantAxisSelection::from_url_values(values.iter().map(String::as_str))
                .unwrap(),
            selection,
        );
    }

    #[test]
    fn matching_and_facet_self_exclusion_keep_one_eligible_variant() {
        // Color: red=11, blue=12, unused green=13. Size: M=21, L=22.
        let tuples = [
            vec![pair(1, 11), pair(2, 21)],
            vec![pair(1, 12), pair(2, 22)],
        ];
        let selection = |pairs| ProductVariantAxisSelection::try_from(pairs).unwrap();
        let red_l = selection(vec![pair(1, 11), pair(2, 22)]);
        assert!(
            !tuples
                .iter()
                .any(|tuple| red_l.matches_eligible_tuple(tuple))
        );
        let red_m = selection(vec![pair(1, 11), pair(2, 21)]);
        assert!(red_m.matches_eligible_tuple(&tuples[0]));
        assert!(!red_m.matches_eligible_tuple(&tuples[1]));
        let both_colors = selection(vec![pair(1, 11), pair(1, 12)]);
        assert_eq!(
            tuples
                .iter()
                .filter(|tuple| both_colors.matches_eligible_tuple(tuple))
                .count(),
            2
        );
        let green = selection(vec![pair(1, 13)]);
        assert!(
            !tuples
                .iter()
                .any(|tuple| green.matches_eligible_tuple(tuple))
        );

        let red_only = red_l.without_axis(Uuid::from_u128(2));
        let matching_sizes = tuples
            .iter()
            .filter(|tuple| red_only.matches_eligible_tuple(tuple))
            .flat_map(|tuple| {
                tuple
                    .iter()
                    .filter(|pair| pair.attribute_id == Uuid::from_u128(2))
            })
            .map(|pair| pair.option_id)
            .collect::<Vec<_>>();
        assert_eq!(matching_sizes, vec![Uuid::from_u128(21)]);
        assert!(!red_only.matches_eligible_tuple(&[pair(1, 11), pair(1, 12)]));
        assert!(!red_only.matches_eligible_tuple(&[]));
        assert!(ProductVariantAxisSelection::default().is_empty());
    }
}

/// Typed predicate for the canonical Product terms materialized by Index.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProductAttributeTermExpr {
    Term(String),
    And(Vec<ProductAttributeTermExpr>),
    Or(Vec<ProductAttributeTermExpr>),
    Not(Box<ProductAttributeTermExpr>),
    Never,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProductResolvedAttributeFilter {
    pub code: String,
    pub predicate: ProductAttributeTermExpr,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ProductStorefrontAttributeFilterResolutionRequest {
    pub fallback_locale: String,
    pub filters: Vec<ProductAttributeFilter>,
}

/// Resolves attribute selections without granting access to the schema administration directory.
#[async_trait]
pub trait ProductStorefrontAttributeFilterReadPort: Send + Sync {
    async fn resolve_storefront_attribute_filters(
        &self,
        context: PortContext,
        request: ProductStorefrontAttributeFilterResolutionRequest,
    ) -> Result<Vec<ProductResolvedAttributeFilter>, PortError>;
}

/// An inclusive range on the current storefront card's exact "from" price.
/// The card currency is part of the filter, not presentation metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorefrontPriceFilter {
    currency_code: String,
    minimum: Option<rust_decimal::Decimal>,
    maximum: Option<rust_decimal::Decimal>,
}

impl StorefrontPriceFilter {
    pub fn from_wire(
        currency_code: Option<&str>,
        minimum: Option<&str>,
        maximum: Option<&str>,
    ) -> Result<Option<Self>, PortError> {
        if minimum.is_none() && maximum.is_none() {
            return Ok(None);
        }
        let filter = Self {
            currency_code: currency_code
                .unwrap_or_default()
                .trim()
                .to_ascii_uppercase(),
            minimum: minimum.map(Self::parse_bound).transpose()?,
            maximum: maximum.map(Self::parse_bound).transpose()?,
        };
        filter.validate_against(Some(filter.currency_code()))?;
        Ok(Some(filter))
    }

    pub fn currency_code(&self) -> &str {
        &self.currency_code
    }

    /// Revalidate at the owner boundary after transport deserialization.
    pub fn validate_against(&self, currency_code: Option<&str>) -> Result<(), PortError> {
        use rust_decimal::Decimal;
        let limit = Decimal::new(9_999_999_999_999_999, 6);
        if self.currency_code.len() != 3
            || !self.currency_code.bytes().all(|ch| ch.is_ascii_uppercase())
            || currency_code != Some(self.currency_code())
            || (self.minimum.is_none() && self.maximum.is_none())
            || self
                .minimum
                .zip(self.maximum)
                .is_some_and(|(min, max)| min > max)
            || self
                .minimum
                .into_iter()
                .chain(self.maximum)
                .any(|amount| amount < Decimal::ZERO || amount > limit || amount.scale() > 6)
        {
            return Err(Self::invalid());
        }
        Ok(())
    }

    pub fn contains(&self, amount: rust_decimal::Decimal) -> bool {
        amount >= rust_decimal::Decimal::ZERO
            && self.minimum.is_none_or(|min| amount >= min)
            && self.maximum.is_none_or(|max| amount <= max)
    }

    fn parse_bound(value: &str) -> Result<rust_decimal::Decimal, PortError> {
        let (whole, fractional) = value
            .split_once('.')
            .map_or((value, None), |(whole, fraction)| (whole, Some(fraction)));
        if whole.is_empty()
            || whole.len() > 10
            || !whole.bytes().all(|ch| ch.is_ascii_digit())
            || fractional.is_some_and(|fraction| {
                fraction.is_empty()
                    || fraction.len() > 6
                    || !fraction.bytes().all(|ch| ch.is_ascii_digit())
            })
        {
            return Err(Self::invalid());
        }
        rust_decimal::Decimal::from_str_exact(value)
            .map(|amount| amount.normalize())
            .map_err(|_| Self::invalid())
    }

    fn invalid() -> PortError {
        PortError::validation(
            "product.storefront_price_filter_invalid",
            "Use a single explicit currency and a valid minimum or maximum catalog price",
        )
    }
}

#[cfg(test)]
mod price_filter_tests {
    use super::StorefrontPriceFilter;
    use rust_decimal::Decimal;

    #[test]
    fn inclusive_decimal_filter_rejects_noncanonical_or_conflicting_bounds() {
        let filter = StorefrontPriceFilter::from_wire(Some("eur"), Some("0"), Some("10.000001"))
            .unwrap()
            .unwrap();
        assert_eq!(filter.currency_code(), "EUR");
        assert!(filter.contains(Decimal::ZERO));
        assert!(filter.contains(Decimal::new(10_000_001, 6)));
        assert!(!filter.contains(Decimal::new(10_000_002, 6)));
        assert!(filter.validate_against(Some("USD")).is_err());
        for invalid in ["-1", "1e2", "1.0000001", "1,99", "", "10000000000"] {
            assert!(StorefrontPriceFilter::from_wire(Some("EUR"), Some(invalid), None).is_err());
        }
        assert!(StorefrontPriceFilter::from_wire(None, Some("0"), None).is_err());
        assert!(StorefrontPriceFilter::from_wire(Some("EUR"), Some("2"), Some("1")).is_err());
    }
}
