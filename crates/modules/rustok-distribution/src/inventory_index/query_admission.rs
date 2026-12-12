use rustok_index::{PostgresIndexQueryAdmissionCatalog, PostgresQueryEntityAdmission, SchemaRef};
use rustok_inventory::source_history::index_projection::POSTGRES_CURRENT_STOCK;
use rustok_product::index_projection::POSTGRES_LIVE_VARIANT_IDENTITIES;

use super::schema::schema_ref;

/// Opt in to a non-serving, same-schema PostgreSQL Inventory comparison.
/// Checks stock and Variant ownership before filters, pages and exact totals.
/// The caller still owns complete Product membership, visibility and stock scope.
pub fn register_inventory_stock_query_admission(
    catalog: &mut PostgresIndexQueryAdmissionCatalog,
) -> rustok_core::Result<SchemaRef> {
    let schema = schema_ref().map_err(admission_error)?;
    let predicate = PostgresQueryEntityAdmission::new(format!(
        r#"
EXISTS (
    SELECT 1 FROM ({POSTGRES_CURRENT_STOCK}) AS stock
    JOIN ({POSTGRES_LIVE_VARIANT_IDENTITIES}) AS variant
      ON variant.tenant_id = stock.tenant_id AND variant.variant_id = stock.variant_id
      AND variant.product_id = stock.product_id
    WHERE stock.tenant_id = {{{{entity}}}}.tenant_id
      AND stock.variant_id = {{{{entity}}}}.entity_id
      AND stock.source_version = {{{{entity}}}}.source_version
      AND {{{{entity}}}}.payload = jsonb_build_object(
          'id', jsonb_build_object('type', 'uuid', 'value', stock.variant_id),
          'baseline_id', jsonb_build_object('type', 'uuid', 'value', stock.baseline_id),
          'product_id', jsonb_build_object('type', 'uuid', 'value', stock.product_id),
          'inventory_item_id', jsonb_build_object('type', 'uuid', 'value', stock.inventory_item_id),
          'stocked', jsonb_build_object('type', 'integer', 'value', stock.stocked),
          'reserved', jsonb_build_object('type', 'integer', 'value', stock.reserved),
          'incoming', jsonb_build_object('type', 'integer', 'value', stock.incoming),
          'available', jsonb_build_object('type', 'integer', 'value', stock.available)
      )
)
"#
    ))
    .map_err(admission_error)?;
    catalog
        .register("inventory", schema.clone(), predicate)
        .map_err(admission_error)?;
    Ok(schema)
}

fn admission_error(error: impl std::fmt::Display) -> rustok_core::Error {
    rustok_core::Error::Validation(format!(
        "Inventory stock Index query admission failed: {error}"
    ))
}
