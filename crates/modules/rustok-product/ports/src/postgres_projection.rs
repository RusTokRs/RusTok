//! Static Product-owned relations for co-located PostgreSQL comparisons.
//!
//! Neither a transport endpoint nor a storefront admission. The consumer
//! supplies the tenant and bounded cohort, and composes this relation into
//! the same native statement as its own owner facts.

/// Canonical live Product identities and inputs to the Commerce collection
/// v1 rule. Columns: tenant_id, product_id, primary_category_id, product_type.
/// A deleted Product is not a candidate; publication admission is separate.
/// Refuse a temporary, view, or wrong-schema relation with the same name.
pub const POSTGRES_COLLECTION_CANDIDATE_FACTS: &str = r#"
SELECT tenant_id, id AS product_id, primary_category_id, product_type
FROM products
WHERE EXISTS (
    SELECT 1 FROM pg_catalog.pg_class installed
    WHERE installed.oid = pg_catalog.to_regclass('products')
      AND installed.relnamespace = pg_catalog.to_regnamespace(pg_catalog.current_schema())
      AND installed.relkind = 'r' AND installed.relpersistence = 'p'
)
"#;
