//! A bounded native channel quantity read tied to Inventory's original source facts.
use rustok_api::PortContext;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseTransaction, DbBackend, EntityTrait, QueryFilter,
    QueryOrder, QuerySelect, Statement,
    sea_query::{LockBehavior, LockType},
};
use uuid::Uuid;

use super::{InventorySourceError as E, InventorySourceRecord, MAX_SOURCE_PAGE, model::record};
use crate::services::public_channel::load_stock_for_verified_skus;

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
    product: &crate::InventoryProductAvailabilityRuntime,
) -> Result<Vec<InventoryChannelStockObservation>, E> {
    read_channel_stock(tx, context, baseline_id, variants, false, product).await
}

/// Pin the baseline and requested revision rows until an explicit destination
/// write or verified read finishes. Inventory changes, including warehouse routing and retained
/// deletion, update these revisions in their owner transaction. A contested
/// lock or a changed repeatable-read snapshot refuses instead of waiting.
pub async fn lock_channel_stock_in_transaction(
    tx: &DatabaseTransaction,
    context: &PortContext,
    baseline_id: Uuid,
    variants: &[Uuid],
    product: &crate::InventoryProductAvailabilityRuntime,
) -> Result<Vec<InventoryChannelStockObservation>, E> {
    read_channel_stock(tx, context, baseline_id, variants, true, product).await
}

async fn read_channel_stock(
    tx: &DatabaseTransaction,
    context: &PortContext,
    baseline_id: Uuid,
    variants: &[Uuid],
    lock: bool,
    product: &crate::InventoryProductAvailabilityRuntime,
) -> Result<Vec<InventoryChannelStockObservation>, E> {
    let keys = super::reader::owner_keys(variants)?;
    let channel = context
        .channel
        .as_deref()
        .filter(|slug| !slug.is_empty())
        .ok_or(E::InvalidRequest)?;
    let tenant = snapshot_tenant(tx, context, baseline_id).await?;
    if lock {
        let baseline = tx
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT baseline_id FROM inventory_source_baselines
             WHERE tenant_id = $1 AND baseline_id = $2 AND active FOR SHARE NOWAIT",
                [tenant.into(), baseline_id.into()],
            ))
            .await?;
        if baseline.is_none() {
            return Err(E::BaselineUnavailable);
        }
        let locked = record::Entity::find()
            .select_only()
            .column(record::Column::VariantId)
            .filter(record::Column::TenantId.eq(tenant))
            .filter(record::Column::BaselineId.eq(baseline_id))
            .filter(record::Column::VariantId.is_in(keys.iter().copied()))
            .order_by_asc(record::Column::VariantId)
            .lock_with_behavior(LockType::Share, LockBehavior::Nowait)
            .into_tuple::<Uuid>()
            .all(tx)
            .await?;
        if !locked.iter().copied().eq(keys.iter().copied()) {
            return Err(E::StateUnverified);
        }
    }
    let records = super::reader::load_records(tx, tenant, baseline_id, variants, keys).await?;
    let live = records
        .iter()
        .filter(|stock| !stock.deleted)
        .map(|stock| stock.variant_id)
        .collect::<Vec<_>>();
    product
        .require_owned_variants_in_tx(tx, tenant, &live)
        .await?;
    let quantities = load_stock_for_verified_skus(tx, tenant, &live, Some(channel)).await?;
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

/// Keyset page of native Inventory identities, including retained deletions.
/// Must share the bound PostgreSQL snapshot with the caller's projection write.
pub async fn scan_channel_stock_keys_in_transaction(
    tx: &DatabaseTransaction,
    context: &PortContext,
    baseline_id: Uuid,
    after: Option<Uuid>,
    limit: usize,
) -> Result<(Vec<Uuid>, bool), E> {
    let tenant = snapshot_tenant(tx, context, baseline_id).await?;
    if !(1..=MAX_SOURCE_PAGE).contains(&limit) || after.is_some_and(|id| id.is_nil()) {
        return Err(E::InvalidRequest);
    }
    let mut query = record::Entity::find()
        .select_only()
        .column(record::Column::VariantId)
        .filter(record::Column::TenantId.eq(tenant))
        .order_by_asc(record::Column::VariantId)
        .limit((limit + 1) as u64);
    if let Some(after) = after {
        query = query.filter(record::Column::VariantId.gt(after));
    }
    let mut keys = query.into_tuple::<Uuid>().all(tx).await?;
    let more = keys.len() > limit;
    keys.truncate(limit);
    if keys.iter().any(Uuid::is_nil) || keys.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(E::StateUnverified);
    }
    Ok((keys, more))
}

pub(super) async fn snapshot_tenant(
    tx: &DatabaseTransaction,
    context: &PortContext,
    baseline_id: Uuid,
) -> Result<Uuid, E> {
    let (tenant, _) = super::scope(context, false)?;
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
    Ok(tenant)
}
