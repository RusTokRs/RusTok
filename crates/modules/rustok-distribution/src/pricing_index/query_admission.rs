use rustok_channel::index_projection::POSTGRES_ACTIVE_CHANNEL_SELECTORS;
use rustok_index::{PostgresIndexQueryAdmissionCatalog, PostgresQueryEntityAdmission, SchemaRef};
use rustok_pricing::index_projection::POSTGRES_BASE_PRICE_REVISIONS;
use rustok_product::index_projection::POSTGRES_LIVE_VARIANT_IDENTITIES;

use super::base_price_index_schema;

/// Opt in only for a non-serving query with native Pricing, Product and Channel
/// in the same PostgreSQL schema as Index. This gates materialized rows, not
/// request authority, Product visibility, or completeness of the projection.
/// Callers still bind a single verified channel and currency.
pub fn register_base_price_query_admission(
    catalog: &mut PostgresIndexQueryAdmissionCatalog,
) -> rustok_core::Result<SchemaRef> {
    let schema = base_price_index_schema()
        .map_err(admission_error)?
        .reference;
    let predicate = PostgresQueryEntityAdmission::new(format!(
        r#"
EXISTS (
    SELECT 1
    FROM ({POSTGRES_LIVE_VARIANT_IDENTITIES}) AS sku
    JOIN ({POSTGRES_BASE_PRICE_REVISIONS}) AS price ON price.variant_id = sku.variant_id
    WHERE sku.tenant_id = {{{{entity}}}}.tenant_id
      AND sku.variant_id = ({{{{entity}}}}.payload #>> '{{variant_id,value}}')::uuid
      AND price.revision = {{{{entity}}}}.source_version
)
AND EXISTS (
    SELECT 1
    FROM ({POSTGRES_ACTIVE_CHANNEL_SELECTORS}) AS channel
    WHERE channel.tenant_id = {{{{entity}}}}.tenant_id
      AND channel.channel_id = ({{{{entity}}}}.payload #>> '{{channel_id,value}}')::uuid
      AND channel.slug = ({{{{entity}}}}.payload #>> '{{channel_slug,value}}')
)
"#
    ))
    .map_err(admission_error)?;
    catalog
        .register("pricing", schema.clone(), predicate)
        .map_err(admission_error)?;
    Ok(schema)
}

fn admission_error(error: impl std::fmt::Display) -> rustok_core::Error {
    rustok_core::Error::Validation(format!("base-price Index query admission failed: {error}"))
}
