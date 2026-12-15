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
            currency_code: currency_code.unwrap_or_default().trim().to_ascii_uppercase(),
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
            || self.minimum.zip(self.maximum).is_some_and(|(min, max)| min > max)
            || self.minimum.into_iter().chain(self.maximum)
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
        let (whole, fractional) = value.split_once('.').map_or((value, None), |(whole, fraction)| {
            (whole, Some(fraction))
        });
        if whole.is_empty() || whole.len() > 10 || !whole.bytes().all(|ch| ch.is_ascii_digit())
            || fractional.is_some_and(|fraction| {
                fraction.is_empty() || fraction.len() > 6 || !fraction.bytes().all(|ch| ch.is_ascii_digit())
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
            .unwrap().unwrap();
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
