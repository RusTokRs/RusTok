//! Durable, exact-scope progress for explicitly enrolled embedded stock backfills.
use sea_orm::{ConnectionTrait, DbBackend};
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        if db.get_database_backend() == DbBackend::Postgres {
            db.execute_unprepared(
                "CREATE TABLE inventory_channel_stock_backfills (
                    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
                    baseline_id UUID NOT NULL,
                    index_storage_id UUID NOT NULL,
                    channel_id UUID NOT NULL,
                    channel_slug VARCHAR(100) NOT NULL CHECK (length(channel_slug) > 0),
                    backfill_id UUID NOT NULL,
                    after_variant_id UUID,
                    completed BOOLEAN NOT NULL,
                    PRIMARY KEY (tenant_id, baseline_id, index_storage_id, channel_id, channel_slug, backfill_id),
                    CHECK (completed = (after_variant_id IS NULL))
                )",
            )
            .await?;
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        if db.get_database_backend() == DbBackend::Postgres {
            db.execute_unprepared("DROP TABLE inventory_channel_stock_backfills")
                .await?;
        }
        Ok(())
    }
}
