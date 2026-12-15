//! Static Channel relations for co-located PostgreSQL projections.
//!
//! Compose these relations in the same native statement as other owners so
//! the caller retains one snapshot and can lock the underlying rows. These
//! are not transport endpoints, and do not authorize storefront traffic.
//! Each relation refuses a shadow table outside the selected current schema.

/// Channel identities and activity in the selected native schema.
/// Columns: tenant_id, channel_id, slug, is_active.
pub const POSTGRES_CHANNEL_SELECTORS: &str = r#"
SELECT tenant_id, id AS channel_id, slug, is_active
FROM channels
WHERE pg_catalog.to_regclass('channels')
      = pg_catalog.to_regclass(pg_catalog.format('%I.channels', pg_catalog.current_schema()))
"#;

/// Active Channel identities in the selected native schema.
/// Columns: tenant_id, channel_id, slug. Supports a caller-owned row lock.
pub const POSTGRES_ACTIVE_CHANNEL_SELECTORS: &str = r#"
SELECT tenant_id, id AS channel_id, slug
FROM channels
WHERE is_active
  AND pg_catalog.to_regclass('channels')
      = pg_catalog.to_regclass(pg_catalog.format('%I.channels', pg_catalog.current_schema()))
"#;
