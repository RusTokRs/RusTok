//! Channel-owned read projections for embedded Index and relation adapters.

pub const SALES_CHANNEL_ROWS_CTE: &str = r#"
sales_channel_index_union AS (
    SELECT
        FALSE AS is_deleted,
        c.tenant_id,
        c.id AS channel_id,
        c.index_revision,
        c.slug,
        COALESCE(translation.name, c.slug) AS name,
        c.is_active,
        c.is_default,
        -- Publication state is derived from `is_active`: the retired free-form
        -- `status` column could contradict it and always held `experimental`.
        CASE WHEN c.is_active THEN 'active' ELSE 'inactive' END AS status
    FROM channels c
    LEFT JOIN LATERAL (
        SELECT value.name
        FROM channel_translations value
        WHERE value.tenant_id = c.tenant_id AND value.channel_id = c.id
        ORDER BY CASE value.locale WHEN 'en' THEN 0 WHEN 'und' THEN 2 ELSE 1 END, value.locale
        LIMIT 1
    ) translation ON TRUE
    WHERE c.tenant_id = $1

    UNION ALL

    SELECT
        TRUE AS is_deleted,
        tombstone.tenant_id,
        tombstone.channel_id,
        tombstone.source_version AS index_revision,
        NULL::text AS slug,
        NULL::text AS name,
        NULL::boolean AS is_active,
        NULL::boolean AS is_default,
        NULL::text AS status
    FROM channel_index_tombstones tombstone
    WHERE tombstone.tenant_id = $1
),
sales_channel_index_rows AS (
    SELECT
        row.*,
        COUNT(*) OVER (
            PARTITION BY row.tenant_id, row.channel_id
        ) AS identity_count
    FROM sales_channel_index_union row
)
"#;

pub const SALES_CHANNEL_ROW_SELECT: &str = r#"
SELECT
    row.is_deleted,
    row.identity_count,
    row.tenant_id,
    row.channel_id,
    row.index_revision,
    row.slug,
    row.name,
    row.is_active,
    row.is_default,
    row.status
FROM sales_channel_index_rows row
"#;

/// Channel identities and activity in the selected native schema.
pub const POSTGRES_CHANNEL_SELECTORS: &str = r#"
SELECT tenant_id, id AS channel_id, slug, is_active
FROM channels
WHERE pg_catalog.to_regclass('channels')
      = pg_catalog.to_regclass(pg_catalog.format('%I.channels', pg_catalog.current_schema()))
"#;

/// Active channel selectors in the selected native schema for an embedded query.
pub const POSTGRES_ACTIVE_CHANNEL_SELECTORS: &str = r#"
SELECT tenant_id, id AS channel_id, slug
FROM channels
WHERE is_active
  AND pg_catalog.to_regclass('channels')
      = pg_catalog.to_regclass(pg_catalog.format('%I.channels', pg_catalog.current_schema()))
"#;

pub const SALES_CHANNEL_QUERY_MATERIALIZED_FRESHNESS: &str = r#"
EXISTS (
    SELECT 1
    FROM channels owner_channel
    WHERE owner_channel.tenant_id = {{entity}}.tenant_id
      AND owner_channel.id = {{entity}}.entity_id
      AND owner_channel.index_revision = {{entity}}.source_version
)
"#;

/// Native relation that callers can compose in the same PostgreSQL statement.
pub const POSTGRES_IDENTITY_GENERATIONS: &str =
    "(SELECT tenant_id, generation FROM channel_index_identity_generations)";
