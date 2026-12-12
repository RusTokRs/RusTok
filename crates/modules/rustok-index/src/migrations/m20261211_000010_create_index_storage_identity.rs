use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::DbBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() == DbBackend::Postgres {
            manager.get_connection().execute_unprepared(
                "CREATE TABLE index_storage_identity (
                     singleton BOOLEAN PRIMARY KEY CHECK (singleton),
                     storage_id UUID NOT NULL CHECK (storage_id <> '00000000-0000-0000-0000-000000000000')
                 )",
            ).await?;
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() == DbBackend::Postgres {
            manager
                .get_connection()
                .execute_unprepared("DROP TABLE index_storage_identity")
                .await?;
        }
        Ok(())
    }
}
