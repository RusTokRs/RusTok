//! A bounded native channel quantity read tied to Inventory's original source facts.
use rustok_api::PortContext;
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, Statement};
use uuid::Uuid;

use super::{InventorySourceError as E, InventorySourceRecord};
use crate::services::load_available_inventory_by_variant_for_public_channel;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InventoryChannelStockObservation {
    pub stock: InventorySourceRecord,
    /// None only for a retained deletion. Zero is a live observation.
    pub available: Option<i32>,
}

/// Read from an existing embedded PostgreSQL snapshot. The caller owns the
/// total transaction deadline and verifies the selected Channel's identity.
pub async fn load_channel_stock_in_transaction(
    tx: &DatabaseTransaction,
    context: &PortContext,
    baseline_id: Uuid,
    variants: &[Uuid],
) -> Result<Vec<InventoryChannelStockObservation>, E> {
    let (tenant, _) = super::scope(context, false)?;
    let keys = super::reader::owner_keys(variants)?;
    let channel = context
        .channel
        .as_deref()
        .filter(|slug| !slug.is_empty())
        .ok_or(E::InvalidRequest)?;
    if tx.get_database_backend() != DbBackend::Postgres {
        return Err(E::Unsupported);
    }
    let state = tx.query_one_raw(Statement::from_string(DbBackend::Postgres,
        "SELECT current_setting('transaction_isolation') = 'repeatable read' AS pinned,
         NOT EXISTS (
             SELECT 1 FROM unnest(ARRAY['inventory_source_baselines','inventory_source_baseline_pages',
                 'inventory_source_records','inventory_source_changes','inventory_items',
                 'inventory_levels','stock_locations','products','product_variants']) AS required(name)
             WHERE pg_catalog.to_regclass(name) IS NULL OR pg_catalog.to_regclass(name)
                 IS DISTINCT FROM pg_catalog.to_regclass(pg_catalog.format('%I.%I', pg_catalog.current_schema(), name))
         ) AS selected"
    )).await?.ok_or(E::StateUnverified)?;
    if !state.try_get::<bool>("", "pinned")? || !state.try_get::<bool>("", "selected")? {
        return Err(E::StateUnverified);
    }
    let baseline = super::saved_baseline(tx, tenant)
        .await?
        .ok_or(E::BaselineUnavailable)?;
    if !baseline.active || baseline.baseline_id != baseline_id {
        return Err(E::BaselineUnavailable);
    }
    let records = super::reader::load_records(tx, tenant, baseline_id, variants, keys).await?;
    let live = records
        .iter()
        .filter(|stock| !stock.deleted)
        .map(|stock| stock.variant_id)
        .collect::<Vec<_>>();
    let quantities =
        load_available_inventory_by_variant_for_public_channel(tx, tenant, &live, Some(channel))
            .await?;
    records
        .into_iter()
        .map(|stock| {
            let available = if stock.deleted {
                None
            } else {
                Some(
                    *quantities
                        .get(&stock.variant_id)
                        .ok_or(E::StateUnverified)?,
                )
            };
            Ok(InventoryChannelStockObservation { stock, available })
        })
        .collect()
}
