//! Inventory-owned relation for explicit embedded PostgreSQL freshness checks.
//!
//! This exposes current source facts only. It asserts neither serving authority
//! nor inventory sellability for a Channel, and does not replace the native port.

pub const POSTGRES_CURRENT_STOCK: &str = r#"
SELECT stock.tenant_id, stock.variant_id, stock.baseline_id, stock.product_id,
       stock.inventory_item_id, stock.source_version, stock.last_change_id, stock.stocked, stock.reserved,
       stock.incoming, stock.stocked - stock.reserved AS available
FROM inventory_source_records stock
JOIN inventory_source_baselines baseline
  ON baseline.tenant_id = stock.tenant_id AND baseline.baseline_id = stock.baseline_id
JOIN inventory_source_baseline_pages receipt
  ON receipt.tenant_id = baseline.tenant_id AND receipt.page_id = baseline.last_page_id
  AND receipt.baseline_id = baseline.baseline_id AND receipt.record_count = baseline.record_count
  AND receipt.page_limit = baseline.last_page_limit
  AND receipt.after_variant_id IS NOT DISTINCT FROM baseline.last_page_after
  AND receipt.next_after IS NOT DISTINCT FROM baseline.last_variant_id
JOIN inventory_source_changes head
  ON head.change_id = stock.last_change_id AND head.tenant_id = stock.tenant_id
  AND head.baseline_id = stock.baseline_id AND head.variant_id = stock.variant_id
  AND head.source_version = stock.source_version
WHERE baseline.active AND receipt.active AND NOT stock.deleted
  AND head.kind IN ('baseline', 'created', 'changed')
  AND pg_catalog.to_regclass('inventory_source_records')
    = pg_catalog.to_regclass(pg_catalog.format('%I.inventory_source_records', pg_catalog.current_schema()))
  AND pg_catalog.to_regclass('inventory_source_baselines')
    = pg_catalog.to_regclass(pg_catalog.format('%I.inventory_source_baselines', pg_catalog.current_schema()))
  AND pg_catalog.to_regclass('inventory_source_baseline_pages')
    = pg_catalog.to_regclass(pg_catalog.format('%I.inventory_source_baseline_pages', pg_catalog.current_schema()))
  AND pg_catalog.to_regclass('inventory_source_changes')
    = pg_catalog.to_regclass(pg_catalog.format('%I.inventory_source_changes', pg_catalog.current_schema()))
"#;
