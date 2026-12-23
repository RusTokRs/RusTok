//! Pricing-owned read contract for embedded Index admission.

use rustok_channel_ports::postgres_projection::POSTGRES_ACTIVE_CHANNEL_SELECTORS;
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, DbErr, Statement};
use thiserror::Error;

use crate::StorefrontVariantBasePriceSnapshot;

/// Current revisions of tracked base-price SKUs. A materialized amount can only
/// be current if the SKU has a counter: the migration backfills existing base
/// rows and the trigger creates counters for subsequent inserts. Only the
/// native table in the selected schema is authoritative for embedded reads.
pub const POSTGRES_BASE_PRICE_REVISIONS: &str = r#"
SELECT variant_id, revision FROM pricing_base_price_revisions
WHERE pg_catalog.to_regclass('pricing_base_price_revisions')
    = pg_catalog.to_regclass(pg_catalog.format(
        '%I.pricing_base_price_revisions', pg_catalog.current_schema()
    ))
"#;

/// Native counters without any remaining base price in any scope. Consumers
/// must also verify the Product deletion; absence of a price does not retire a SKU.
pub const POSTGRES_RETIRED_BASE_PRICE_REVISIONS: &str = r#"
SELECT tracked.variant_id, tracked.revision
FROM pricing_base_price_revisions tracked
WHERE pg_catalog.to_regclass('pricing_base_price_revisions')
    = pg_catalog.to_regclass(pg_catalog.format('%I.pricing_base_price_revisions', pg_catalog.current_schema()))
  AND pg_catalog.to_regclass('prices')
    = pg_catalog.to_regclass(pg_catalog.format('%I.prices', pg_catalog.current_schema()))
  AND NOT EXISTS (
      SELECT 1 FROM prices p WHERE p.variant_id = tracked.variant_id
      AND p.price_list_id IS NULL AND p.region_id IS NULL
      AND p.min_quantity IS NULL AND p.max_quantity IS NULL
  )
"#;

#[derive(Debug, Error)]
pub enum BasePriceBaselineError {
    #[error("base-price baselines require native PostgreSQL owners")]
    UnsupportedBackend,
    #[error("a base-price baseline owner or the Pricing schema is not current")]
    NotCurrent,
    #[error("could not initialize base-price baselines")]
    Database(#[from] DbErr),
}

/// Explicit preparation for an Index link fence. Track version 1 only for
/// live SKUs that Pricing observed without an eligible price at version 1.
/// An existing counter always wins, including a concurrent first-price write.
/// The caller supplies the same-schema native owner transaction and its
/// statement deadline, and must roll back on error. This neither confirms
/// current absence nor writes Index; always run the normal delivery fence.
/// The native composition supplies the trusted Product-owned static
/// live-variant projection (tenant_id, variant_id, product_id). This is not a
/// transport parameter or caller-supplied SQL; keep it in the same statement
/// so the Product and Channel share locks protect the Pricing version seed.
pub async fn provision_base_price_baselines(
    transaction: &DatabaseTransaction,
    snapshot: &StorefrontVariantBasePriceSnapshot,
    product_live_variant_identities: &'static str,
) -> Result<u64, BasePriceBaselineError> {
    if transaction.get_database_backend() != DbBackend::Postgres {
        return Err(BasePriceBaselineError::UnsupportedBackend);
    }
    let candidates = snapshot
        .items()
        .iter()
        .filter(|row| row.base_price_revision == 1 && row.item.price.is_none())
        .map(|row| {
            serde_json::json!({
                "variant_id": row.item.variant_id,
                "product_id": row.item.product_id,
            })
        })
        .collect::<Vec<_>>();
    if candidates.is_empty() {
        return Ok(0);
    }
    let count = candidates.len() as i64;
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            format!(
                r#"
WITH eligible AS MATERIALIZED (
    SELECT sku.variant_id
    FROM pg_catalog.jsonb_to_recordset($4::jsonb) AS requested(variant_id uuid, product_id uuid)
    JOIN ({product_live_variant_identities}) AS sku
      ON sku.tenant_id = $1 AND sku.variant_id = requested.variant_id
     AND sku.product_id = requested.product_id
    JOIN ({POSTGRES_ACTIVE_CHANNEL_SELECTORS}) AS channel
      ON channel.tenant_id = $1 AND channel.channel_id = $2 AND channel.slug = $3
    ORDER BY sku.variant_id
    FOR SHARE OF sku, channel NOWAIT
), admitted AS (
    SELECT count(*) = $5
       AND pg_catalog.to_regclass('pricing_base_price_revisions')
           = pg_catalog.to_regclass(pg_catalog.format(
               '%I.pricing_base_price_revisions', pg_catalog.current_schema()
           )) AS current
    FROM eligible
), seeded AS (
    INSERT INTO pricing_base_price_revisions (variant_id, revision)
    SELECT variant_id, 1 FROM eligible WHERE (SELECT current FROM admitted)
    ORDER BY variant_id
    ON CONFLICT (variant_id) DO NOTHING
    RETURNING variant_id
)
SELECT COALESCE(current, FALSE) AS current, (SELECT count(*) FROM seeded) AS inserted
FROM admitted
"#
            ),
            [
                snapshot.tenant_id().into(),
                snapshot.channel_id().into(),
                snapshot.channel_slug().to_owned().into(),
                serde_json::Value::Array(candidates).into(),
                count.into(),
            ],
        ))
        .await?
        .ok_or(BasePriceBaselineError::NotCurrent)?;
    if !row.try_get::<bool>("", "current")? {
        return Err(BasePriceBaselineError::NotCurrent);
    }
    let inserted: i64 = row.try_get("", "inserted")?;
    Ok(inserted as u64)
}
