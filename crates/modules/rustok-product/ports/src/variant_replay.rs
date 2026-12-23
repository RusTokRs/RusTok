/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const PRODUCT_VARIANT_REPLAY_READ_CLAIM: &str = "product:variant_replay:read";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProductVariantReplayScan {
    pub after_variant_id: Option<Uuid>,
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProductVariantReplayPage {
    pub entries: Vec<ProductVariantReplayEntry>,
    pub next_after_variant_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProductVariantReplayEntry {
    pub tenant_id: Uuid,
    pub variant_id: Uuid,
    pub source_version: u64,
    pub state: ProductVariantReplayState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProductVariantReplayState {
    Live(ProductVariantReplayFields),
    Deleted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProductVariantReplayFields {
    pub product_id: Uuid,
    pub sku: Option<String>,
    pub barcode: Option<String>,
    pub shipping_profile_slug: Option<String>,
    pub ean: Option<String>,
    pub upc: Option<String>,
    pub inventory_policy: String,
    pub inventory_management: String,
    pub inventory_quantity: i32,
    pub weight_unit: Option<String>,
    pub combination_identity: Option<String>,
    /// Complete canonical tuple, ordered by attribute UUID. Empty for a no-axis SKU.
    pub axis_values: Vec<crate::VariantAxisValueInput>,
    pub position: i32,
}

/// Convert the already canonical tuple into indivisible Index filter terms.
/// The wire has no compatibility default: absent assignments are not an empty tuple.
pub fn variant_axis_index_terms(
    values: &[crate::VariantAxisValueInput],
) -> Result<Vec<String>, PortError> {
    if values.len() > crate::MAX_VARIANT_AXES
        || values
            .iter()
            .any(|pair| pair.attribute_id.is_nil() || pair.option_id.is_nil())
        || values
            .windows(2)
            .any(|pair| pair[0].attribute_id >= pair[1].attribute_id)
    {
        return Err(PortError::invariant_violation(
            "product.variant_replay_invalid_axis_tuple",
            "Invalid canonical Product variant axis tuple",
        ));
    }
    Ok(values
        .iter()
        .map(|pair| format!("{}:{}", pair.attribute_id, pair.option_id))
        .collect())
}

/// Reads Product-owned revisions and retained deletion identities for Index replay.
#[async_trait]
pub trait ProductVariantReplayPort: Send + Sync {
    async fn scan_variant_replay(
        &self,
        context: PortContext,
        request: ProductVariantReplayScan,
    ) -> Result<ProductVariantReplayPage, PortError>;

    async fn load_variant_replay(
        &self,
        context: PortContext,
        variant_ids: Vec<Uuid>,
    ) -> Result<Vec<ProductVariantReplayEntry>, PortError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_terms_preserve_pairs_and_refuse_ambiguous_tuples() {
        let pair = |attribute, option| crate::VariantAxisValueInput {
            attribute_id: Uuid::from_u128(attribute),
            option_id: Uuid::from_u128(option),
        };
        let red = pair(1, 11);
        let medium = pair(2, 21);
        assert_eq!(
            variant_axis_index_terms(&[red.clone(), medium.clone()]).unwrap(),
            vec![
                format!("{}:{}", red.attribute_id, red.option_id),
                format!("{}:{}", medium.attribute_id, medium.option_id)
            ]
        );
        assert!(variant_axis_index_terms(&[medium, red.clone()]).is_err());
        assert!(variant_axis_index_terms(&[red.clone(), pair(1, 12)]).is_err());
        assert!(variant_axis_index_terms(&[pair(0, 11)]).is_err());
        assert!(variant_axis_index_terms(&[pair(1, 0)]).is_err());
        let over_limit = (1..=crate::MAX_VARIANT_AXES as u128 + 1)
            .map(|id| pair(id, 100))
            .collect::<Vec<_>>();
        assert!(variant_axis_index_terms(&over_limit).is_err());
        assert!(variant_axis_index_terms(&[]).unwrap().is_empty());
    }
}
