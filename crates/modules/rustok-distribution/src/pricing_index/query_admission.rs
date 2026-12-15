use rustok_channel_ports::postgres_projection::POSTGRES_ACTIVE_CHANNEL_SELECTORS;
use rustok_index::{PostgresIndexQueryAdmissionCatalog, PostgresQueryEntityAdmission, SchemaRef};
use rustok_pricing::index_projection::POSTGRES_BASE_PRICE_REVISIONS;
use rustok_product::index_projection::POSTGRES_LIVE_VARIANT_IDENTITIES;

use super::{base_price_index_schema, base_price_link_index_schema};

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
    register_admission(catalog, schema, owner_scope_predicate())
}

/// Admit scoped Variant membership only while its owner revision and exact
/// Price representation are current. Missing and broken edges are not proof
/// of absence. Callers still select one verified Channel and currency, and
/// keep this comparison separate from serving authorization.
pub fn register_base_price_link_query_admission(
    catalog: &mut PostgresIndexQueryAdmissionCatalog,
) -> rustok_core::Result<SchemaRef> {
    let schema = base_price_link_index_schema()
        .map_err(admission_error)?
        .reference;
    let price = base_price_index_schema().map_err(admission_error)?;
    let fingerprint = price.fingerprint().map_err(admission_error)?;
    let version = price.reference.version.get();
    let owner = owner_scope_predicate();
    let predicate = format!(
        r#"
{owner}
AND pg_catalog.to_regclass('index_entities')
    = pg_catalog.to_regclass(pg_catalog.format('%I.index_entities', pg_catalog.current_schema()))
AND pg_catalog.to_regclass('index_links')
    = pg_catalog.to_regclass(pg_catalog.format('%I.index_links', pg_catalog.current_schema()))
AND EXISTS (
    SELECT 1 FROM index_entities price_row
    WHERE price_row.tenant_id = {{{{entity}}}}.tenant_id
      AND price_row.module_name = 'rustok-pricing'
      AND price_row.entity_name = 'variant-base-price'
      AND price_row.schema_version = {version}
      AND price_row.schema_fingerprint = '{fingerprint}'
      AND price_row.entity_id = {{{{entity}}}}.entity_id
      AND price_row.locale_key = ''
      AND price_row.source_version = {{{{entity}}}}.source_version
      AND ((price_row.is_deleted AND price_row.payload IS NULL) OR (
          NOT price_row.is_deleted
          AND price_row.payload #>> '{{variant_id,value}}' = {{{{entity}}}}.payload #>> '{{variant_id,value}}'
          AND price_row.payload #>> '{{channel_id,value}}' = {{{{entity}}}}.payload #>> '{{channel_id,value}}'
          AND price_row.payload #>> '{{channel_slug,value}}' = {{{{entity}}}}.payload #>> '{{channel_slug,value}}'
          AND price_row.payload #>> '{{currency_code,value}}' = {{{{entity}}}}.payload #>> '{{currency_code,value}}'
      ))
      AND (
          SELECT CASE WHEN price_row.is_deleted THEN count(*) = 0
                 ELSE count(*) = 1 AND bool_and(
                     edge.target_module = price_row.module_name
                     AND edge.target_entity = price_row.entity_name
                     AND edge.target_schema_version = price_row.schema_version
                     AND edge.target_entity_id = price_row.entity_id
                     AND edge.target_locale_key = price_row.locale_key
                 ) END
          FROM index_links edge
          WHERE edge.tenant_id = {{{{entity}}}}.tenant_id
            AND edge.source_module = {{{{entity}}}}.module_name
            AND edge.source_entity = {{{{entity}}}}.entity_name
            AND edge.source_schema_version = {{{{entity}}}}.schema_version
            AND edge.source_entity_id = {{{{entity}}}}.entity_id
            AND edge.source_locale_key = {{{{entity}}}}.locale_key
            AND edge.source_version = {{{{entity}}}}.source_version
            AND edge.link_name = 'price'
      )
)
"#
    );
    register_admission(catalog, schema, predicate)
}

fn owner_scope_predicate() -> String {
    format!(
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
    )
}

fn register_admission(
    catalog: &mut PostgresIndexQueryAdmissionCatalog,
    schema: SchemaRef,
    sql: String,
) -> rustok_core::Result<SchemaRef> {
    let predicate = PostgresQueryEntityAdmission::new(sql).map_err(admission_error)?;
    catalog
        .register("pricing", schema.clone(), predicate)
        .map_err(admission_error)?;
    Ok(schema)
}

fn admission_error(error: impl std::fmt::Display) -> rustok_core::Error {
    rustok_core::Error::Validation(format!("base-price Index query admission failed: {error}"))
}
