//! Non-serving comparison of one complete buyer commerce scope.
use std::collections::{BTreeMap, BTreeSet};

use rustok_api::{PortContext, PortError};
use rustok_marketplace_listing::{
    BuyerSellerMatchRequest, buyer_offer_source::NativeMarketplaceSellerBuyerRevisionPort,
};
use rustok_pricing::StorefrontVariantBasePriceSnapshot;
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, DbErr, Statement};
use thiserror::Error;
use uuid::Uuid;

use crate::{
    inventory_index::{
        ChannelStockRefresh, ChannelStockRefreshError, verify_channel_stock_in_index_snapshot,
    },
    marketplace_index::verify_buyer_offers_in_index_snapshot,
    pricing_index::{
        BasePriceIndexLinkFenceError, lock_base_price_index_link_plan, plan_base_price_index_links,
        verify_base_price_scope_in_index_snapshot,
    },
};

/// Bind all three inputs to an already Product-admitted candidate set. Domain
/// claims still belong to the respective Inventory and Marketplace contexts.
pub struct CommerceIndexScope<'a> {
    pub prices: &'a StorefrontVariantBasePriceSnapshot,
    pub stock: &'a ChannelStockRefresh,
    pub buyer: &'a BuyerSellerMatchRequest,
    pub buyer_context: &'a PortContext,
    pub seller_revision: Option<&'a NativeMarketplaceSellerBuyerRevisionPort>,
}

#[derive(Debug, Error)]
pub enum CommerceIndexReadError {
    #[error("commerce verification requires the same complete live SKU set, tenant, and channel")]
    Scope,
    #[error("commerce verification requires a PostgreSQL owner snapshot")]
    OwnerSnapshot,
    #[error(transparent)]
    Price(#[from] BasePriceIndexLinkFenceError),
    #[error(transparent)]
    Stock(#[from] ChannelStockRefreshError),
    #[error(transparent)]
    Buyer(#[from] PortError),
    #[error("the commerce owner snapshot could not be verified")]
    Database(#[from] DbErr),
}

/// Lock native owner facts in the caller's repeatable-read PostgreSQL
/// transaction and verify all three input batches on the supplied Index
/// snapshot. Use that same Index snapshot for selection, sort and count.
/// Keep the owner transaction alive through that read and discard a result
/// if its session was lost. The caller owns both transactions, their common
/// deadline, Product admission and cursor policy. No repair, fallback, or
/// serving registration is implied.
pub async fn verify_commerce_in_index_snapshot(
    owner: &DatabaseTransaction,
    index: &DatabaseTransaction,
    scope: CommerceIndexScope<'_>,
) -> Result<BTreeMap<Uuid, i32>, CommerceIndexReadError> {
    use CommerceIndexReadError as E;
    let CommerceIndexScope {
        prices,
        stock,
        buyer,
        buyer_context,
        seller_revision,
    } = scope;
    let channel = Some(prices.channel_slug());
    let tenant = |context: &PortContext| context.tenant_id.parse::<Uuid>().ok();
    if tenant(&stock.context) != Some(prices.tenant_id())
        || tenant(buyer_context) != Some(prices.tenant_id())
        || stock.channel_id != prices.channel_id()
        || stock.context.channel.as_deref() != channel
        || buyer_context.channel.as_deref() != channel
        || Some(buyer.channel_slug.as_str()) != channel
        || prices.items().is_empty()
        || prices.items().len() > rustok_inventory::source_history::MAX_SOURCE_PAGE
        || !prices.deleted_revisions().is_empty()
    {
        return Err(E::Scope);
    }
    let candidates: BTreeMap<_, _> = prices
        .items()
        .iter()
        .map(|row| (row.item.variant_id, row.item.product_id))
        .collect();
    if candidates.len() != prices.items().len()
        || stock.variants.len() != candidates.len()
        || !stock
            .variants
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .eq(candidates.keys().copied())
        || buyer.candidates.len() != candidates.len()
        || buyer
            .candidates
            .iter()
            .map(|sku| (sku.variant_id, sku.product_id))
            .collect::<BTreeMap<_, _>>()
            != candidates
    {
        return Err(E::Scope);
    }
    if owner.get_database_backend() != DbBackend::Postgres {
        return Err(E::OwnerSnapshot);
    }
    let isolation = owner
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT current_setting('transaction_isolation') AS isolation",
        ))
        .await?
        .ok_or(E::OwnerSnapshot)?
        .try_get::<String>("", "isolation")?;
    if !matches!(isolation.as_str(), "repeatable read" | "serializable") {
        return Err(E::OwnerSnapshot);
    }

    lock_base_price_index_link_plan(
        owner,
        &plan_base_price_index_links(prices).map_err(BasePriceIndexLinkFenceError::from)?,
    )
    .await?;
    verify_base_price_scope_in_index_snapshot(index, stock.index_storage_id, prices).await?;
    let stock_rows = verify_channel_stock_in_index_snapshot(owner, index, stock).await?;
    let offers = verify_buyer_offers_in_index_snapshot(
        owner,
        index,
        stock.index_storage_id,
        seller_revision,
        buyer_context,
        buyer,
    )
    .await?;
    let offers: BTreeSet<_> = offers
        .into_iter()
        .map(|offer| offer.candidate.variant_id)
        .collect();
    let mut eligible = BTreeMap::new();
    for row in stock_rows {
        if candidates.get(&row.variant_id) != Some(&row.product_id) {
            return Err(E::Scope);
        }
        let quantity = row.available.ok_or(E::Scope)?;
        eligible.insert(
            row.variant_id,
            if offers.contains(&row.variant_id) {
                quantity
            } else {
                0
            },
        );
    }
    if eligible.len() != candidates.len() {
        return Err(E::Scope);
    }
    Ok(eligible)
}
