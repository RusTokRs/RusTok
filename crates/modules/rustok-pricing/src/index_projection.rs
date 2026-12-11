//! Pricing-owned read contract for embedded Index admission.

/// Current revisions of tracked base-price SKUs. A materialized amount can only
/// be current if the SKU has a counter: the migration backfills existing base
/// rows and the trigger creates counters for subsequent inserts.
pub const POSTGRES_BASE_PRICE_REVISIONS: &str =
    "SELECT variant_id, revision FROM pricing_base_price_revisions";
