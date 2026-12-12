use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::DbBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() == DbBackend::Postgres {
            manager
                .get_connection()
                .execute_unprepared(
                    "ALTER TABLE pricing_base_price_refresh_config
                    ADD COLUMN sweep_due_at TIMESTAMPTZ,
                    ADD COLUMN sweep_after_variant_id UUID,
                    ADD COLUMN sweep_lease_id UUID,
                    ADD COLUMN sweep_lease_until TIMESTAMPTZ,
                    ADD CONSTRAINT chk_price_refresh_sweep_lease
                        CHECK ((sweep_lease_id IS NULL) = (sweep_lease_until IS NULL))",
                )
                .await?;
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() == DbBackend::Postgres {
            manager
                .get_connection()
                .execute_unprepared(
                    "ALTER TABLE pricing_base_price_refresh_config
                    DROP COLUMN sweep_due_at, DROP COLUMN sweep_after_variant_id,
                    DROP COLUMN sweep_lease_id, DROP COLUMN sweep_lease_until",
                )
                .await?;
        }
        Ok(())
    }
}
