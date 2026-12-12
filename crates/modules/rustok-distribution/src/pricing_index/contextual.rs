//! Owner-resolved contextual prices for bounded, non-serving Index comparisons.
use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use rustok_api::{PortContext, PortError};
use rustok_pricing::{
    MAX_PRICE_RESOLUTION_VARIANTS, PriceResolutionContext, PricingService,
    ResolveProductPricesRequest,
};
use thiserror::Error;
use uuid::Uuid;

/// A complete Product-admitted batch and its SKU eligibility from other
/// predicates. Price selection can narrow this set, never expand it.
pub struct ContextualPriceSelection<'a> {
    pub candidates: &'a BTreeMap<Uuid, Uuid>, // SKU -> Product
    pub eligible_skus: &'a BTreeSet<Uuid>,
    pub pricing: PriceResolutionContext,
    pub ceiling: Option<Decimal>,
}

#[derive(Debug, Error)]
pub enum ContextualPriceComparisonError {
    #[error("the context or bounded Product/SKU selection is incomplete")]
    Scope,
    #[error("the contextual price observation is outside its time window")]
    OutsideWindow,
    #[error(transparent)]
    Pricing(#[from] PortError),
}

/// One frozen shadow comparison. Not a cache or page cursor across requests.
/// Mutations may supersede it even before the observed list's time boundary.
pub struct ContextualPriceComparison {
    observed_at: DateTime<Utc>,
    valid_before: Option<DateTime<Utc>>,
    ordered: Vec<(Decimal, Uuid)>,
}

impl ContextualPriceComparison {
    pub fn observed_at(&self) -> DateTime<Utc> {
        self.observed_at
    }

    pub fn valid_before(&self) -> Option<DateTime<Utc>> {
        self.valid_before
    }

    /// Complete priced Product order, so the caller can compare both slices and
    /// the total. Supply the trusted read clock at the point of comparison.
    pub fn order_at(
        &self,
        as_of: DateTime<Utc>,
    ) -> Result<&[(Decimal, Uuid)], ContextualPriceComparisonError> {
        if as_of < self.observed_at || self.valid_before.is_some_and(|end| as_of >= end) {
            return Err(ContextualPriceComparisonError::OutsideWindow);
        }
        Ok(&self.ordered)
    }
}

/// Resolve native effective amounts for the whole bounded SKU scope before
/// reducing to Products. Never reuse the base-price Index whenever a list,
/// region or tier affects order. No Index write, quote or host fallback.
pub async fn prepare_contextual_price_comparison(
    pricing: &PricingService,
    context: PortContext,
    selection: ContextualPriceSelection<'_>,
) -> Result<ContextualPriceComparison, ContextualPriceComparisonError> {
    use ContextualPriceComparisonError as E;
    let ContextualPriceSelection {
        candidates,
        eligible_skus,
        pricing: scope,
        ceiling,
    } = selection;
    if !(1..=MAX_PRICE_RESOLUTION_VARIANTS).contains(&candidates.len())
        || candidates.values().any(Uuid::is_nil)
        || eligible_skus
            .iter()
            .any(|sku| !candidates.contains_key(sku))
        || ceiling.is_some_and(|amount| amount < Decimal::ZERO)
    {
        return Err(E::Scope);
    }
    let observation = pricing
        .prepare_price_comparison(
            context,
            ResolveProductPricesRequest {
                product_id: None,
                variant_ids: candidates.keys().copied().collect(),
                pricing: scope,
            },
        )
        .await?;
    let snapshot = observation.snapshot();
    if snapshot.context.channel_id.is_none()
        || snapshot.context.channel_slug.is_none()
        || snapshot.items.len() != candidates.len()
    {
        return Err(E::Scope);
    }
    let mut seen = BTreeSet::new();
    let mut minimum = BTreeMap::<Uuid, Decimal>::new();
    for row in &snapshot.items {
        if candidates.get(&row.variant_id) != Some(&row.product_id) || !seen.insert(row.variant_id)
        {
            return Err(E::Scope);
        }
        if let Some(price) = &row.price
            && eligible_skus.contains(&row.variant_id)
            && ceiling.is_none_or(|amount| price.amount <= amount)
        {
            minimum
                .entry(row.product_id)
                .and_modify(|amount| *amount = (*amount).min(price.amount))
                .or_insert(price.amount);
        }
    }
    let mut ordered: Vec<_> = minimum
        .into_iter()
        .map(|(id, amount)| (amount, id))
        .collect();
    ordered.sort_unstable();
    Ok(ContextualPriceComparison {
        observed_at: snapshot.resolved_at,
        valid_before: observation.valid_before(),
        ordered,
    })
}
