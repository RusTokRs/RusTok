use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{DbBackend, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

// Keep one durable handoff per SKU, not a global commit-order stream. By
// default all existing and newly tracked revisions need reconciliation.
const UP: &str = r#"
    ALTER TABLE pricing_base_price_revisions
        ADD COLUMN refreshed_revision BIGINT NOT NULL DEFAULT 0,
        ADD CONSTRAINT chk_pricing_base_price_refreshed_revision
            CHECK (refreshed_revision >= 0 AND refreshed_revision <= revision);

    CREATE INDEX idx_pricing_base_price_pending_refresh
        ON pricing_base_price_revisions (variant_id)
        WHERE refreshed_revision < revision;

    -- Call only after all configured projections of this exact revision are
    -- durable. PostgreSQL rechecks revision after any concurrent row writer.
    CREATE FUNCTION pricing_complete_base_price_refresh(target_variant UUID, expected_revision BIGINT)
    RETURNS BOOLEAN
    LANGUAGE SQL SET search_path FROM CURRENT AS $$
        WITH completed AS (
            UPDATE pricing_base_price_revisions
            SET refreshed_revision = expected_revision
            WHERE variant_id = target_variant
              AND revision = expected_revision
              AND refreshed_revision < expected_revision
            RETURNING 1
        )
        SELECT EXISTS (SELECT 1 FROM completed);
    $$;
"#;

const DOWN: &str = r#"
    DROP FUNCTION pricing_complete_base_price_refresh(UUID, BIGINT);
    DROP INDEX idx_pricing_base_price_pending_refresh;
    ALTER TABLE pricing_base_price_revisions DROP COLUMN refreshed_revision;
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        let transaction = manager.get_connection().begin().await?;
        transaction.execute_unprepared(UP).await?;
        transaction.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        let transaction = manager.get_connection().begin().await?;
        transaction.execute_unprepared(DOWN).await?;
        transaction.commit().await
    }
}
