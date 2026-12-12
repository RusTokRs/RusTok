use rustok_api::PortContext;
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, Statement, Value};
use uuid::Uuid;

use super::{InventorySourceError as E, channel_snapshot::snapshot_tenant};

#[derive(Clone)]
pub struct InventoryChannelBackfillKey {
    pub index_storage_id: Uuid,
    pub channel_id: Uuid,
    pub channel_slug: String,
    pub backfill_id: Uuid,
}

/// A transaction-bound checkpoint. Dropping the transaction releases its lock.
pub struct InventoryChannelBackfill<'a> {
    tx: &'a DatabaseTransaction,
    scope: [Value; 6],
    pub after: Option<Uuid>,
}

pub enum InventoryChannelBackfillState<'a> {
    Busy,
    Complete,
    Ready(InventoryChannelBackfill<'a>),
}

impl<'a> InventoryChannelBackfill<'a> {
    pub async fn begin(
        tx: &'a DatabaseTransaction,
        context: &PortContext,
        baseline_id: Uuid,
        key: &InventoryChannelBackfillKey,
    ) -> Result<InventoryChannelBackfillState<'a>, E> {
        if key.index_storage_id.is_nil()
            || key.channel_id.is_nil()
            || key.backfill_id.is_nil()
            || key.channel_slug.len() > 100
            || key.channel_slug.is_empty()
            || context.channel.as_deref() != Some(key.channel_slug.as_str())
        {
            return Err(E::InvalidRequest);
        }
        let tenant = snapshot_tenant(tx, context, baseline_id).await?;
        let gate = tx.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT pg_catalog.to_regclass('inventory_channel_stock_backfills') IS NOT NULL
                AND pg_catalog.to_regclass('inventory_channel_stock_backfills') =
                pg_catalog.to_regclass(pg_catalog.format('%I.inventory_channel_stock_backfills', pg_catalog.current_schema())) AS selected,
                pg_catalog.pg_try_advisory_xact_lock(pg_catalog.hashtextextended($1, 0)) AS acquired",
            [format!("inventory-channel-stock-backfill:{tenant}:{baseline_id}:{}:{}:{}:{}",
                key.index_storage_id, key.channel_id, key.backfill_id, key.channel_slug).into()],
        )).await?.ok_or(E::StateUnverified)?;
        if !gate.try_get::<bool>("", "selected")? {
            return Err(E::StateUnverified);
        }
        if !gate.try_get::<bool>("", "acquired")? {
            return Ok(InventoryChannelBackfillState::Busy);
        }
        let scope = [
            tenant.into(),
            baseline_id.into(),
            key.index_storage_id.into(),
            key.channel_id.into(),
            key.channel_slug.clone().into(),
            key.backfill_id.into(),
        ];
        let previous = tx
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT after_variant_id, completed FROM inventory_channel_stock_backfills
             WHERE (tenant_id, baseline_id, index_storage_id, channel_id, channel_slug, backfill_id)
                   = ($1, $2, $3, $4, $5, $6)",
                scope.clone(),
            ))
            .await?;
        let after = match previous {
            Some(row) if row.try_get::<bool>("", "completed")? => {
                return Ok(InventoryChannelBackfillState::Complete);
            }
            Some(row) => {
                let id: Uuid = row.try_get("", "after_variant_id")?;
                if id.is_nil() {
                    return Err(E::StateUnverified);
                }
                Some(id)
            }
            None => None,
        };
        Ok(InventoryChannelBackfillState::Ready(Self {
            tx,
            scope,
            after,
        }))
    }

    /// Persist progress on the same transaction that wrote the page. An
    /// overlapping older snapshot cannot overwrite a later committed cursor.
    pub async fn advance(self, next: Option<Uuid>) -> Result<(), E> {
        if next.is_some_and(|id| id.is_nil() || self.after.is_some_and(|after| id <= after)) {
            return Err(E::StateUnverified);
        }
        let previous = self.after;
        let params =
            self.scope
                .into_iter()
                .chain([next.into(), next.is_none().into(), previous.into()]);
        let result = self.tx.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO inventory_channel_stock_backfills
                (tenant_id, baseline_id, index_storage_id, channel_id, channel_slug, backfill_id, after_variant_id, completed)
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
             ON CONFLICT (tenant_id, baseline_id, index_storage_id, channel_id, channel_slug, backfill_id)
             DO UPDATE SET after_variant_id = EXCLUDED.after_variant_id, completed = EXCLUDED.completed
             WHERE NOT inventory_channel_stock_backfills.completed
                AND inventory_channel_stock_backfills.after_variant_id IS NOT DISTINCT FROM $9",
            params,
        )).await?;
        if result.rows_affected() != 1 {
            return Err(E::Conflict);
        }
        Ok(())
    }
}
