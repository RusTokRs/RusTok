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
                    "CREATE TABLE pricing_base_price_refresh_config (
                         tenant_id UUID PRIMARY KEY REFERENCES tenants(id) ON DELETE CASCADE,
                         configuration_id UUID NOT NULL CHECK (configuration_id <> '00000000-0000-0000-0000-000000000000'),
                         scopes JSONB NOT NULL CHECK (jsonb_typeof(scopes) = 'array' AND jsonb_array_length(scopes) BETWEEN 1 AND 8)
                     )",
                )
                .await?;
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() == DbBackend::Postgres {
            manager
                .get_connection()
                .execute_unprepared("DROP TABLE pricing_base_price_refresh_config")
                .await?;
        }
        Ok(())
    }
}
