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
