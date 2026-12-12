//! Pricing-owned read contract for embedded Index admission.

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
