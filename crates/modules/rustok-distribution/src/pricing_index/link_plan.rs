use rustok_index::LinkedEntityKey;
use rustok_pricing::StorefrontVariantBasePriceSnapshot;
use uuid::Uuid;

use super::{
    BasePriceIndexApplyError, base_price_index_schema, price_source_version, snapshot_price_key,
};

/// Observed membership for exactly one owner-verified tenant, Channel and currency.
/// This is a snapshot plan, not evidence that those links are current in Index.
#[derive(Debug, PartialEq, Eq)]
pub struct BasePriceIndexLinkPlan {
    pub tenant_id: Uuid,
    pub channel_id: Uuid,
    pub channel_slug: String,
    pub currency_code: String,
    pub variants: Vec<BasePriceIndexLinkObservation>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct BasePriceIndexLinkObservation {
    pub product_id: Uuid,
    pub variant_id: Uuid,
    pub price_revision: u64,
    /// None means Pricing observed no price for this live SKU in this scope.
    /// A zero amount still has a target. A SKU missing from the plan is unknown.
    pub target: Option<LinkedEntityKey>,
}

/// Derive Variant-to-Price edges from the same owner snapshot as Price mutations.
/// Never derive empty edges from missing Index rows. Retained Product deletion
/// evidence is Price cleanup work, not membership for a live Variant.
/// A future graph publisher must fence these observations against current owner
/// state and Price delivery before applying them. This function writes nothing.
pub fn plan_base_price_index_links(
    snapshot: &StorefrontVariantBasePriceSnapshot,
) -> Result<BasePriceIndexLinkPlan, BasePriceIndexApplyError> {
    let schema = base_price_index_schema()?.reference;
    let variants = snapshot
        .items()
        .iter()
        .map(|row| {
            let target = row.item.price.as_ref().map(|_| {
                let key = snapshot_price_key(snapshot, &schema, row.item.variant_id);
                LinkedEntityKey {
                    schema: key.schema,
                    entity_id: key.entity_id,
                    locale: key.locale,
                }
            });
            Ok(BasePriceIndexLinkObservation {
                product_id: row.item.product_id,
                variant_id: row.item.variant_id,
                price_revision: price_source_version(row.base_price_revision)?,
                target,
            })
        })
        .collect::<Result<Vec<_>, BasePriceIndexApplyError>>()?;
    Ok(BasePriceIndexLinkPlan {
        tenant_id: snapshot.tenant_id(),
        channel_id: snapshot.channel_id(),
        channel_slug: snapshot.channel_slug().to_owned(),
        currency_code: snapshot.currency_code().to_owned(),
        variants,
    })
}
