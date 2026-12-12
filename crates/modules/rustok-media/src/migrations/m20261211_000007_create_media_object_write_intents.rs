use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let transaction = manager.get_connection().begin().await?;
        // No cascading tenant/asset foreign key: this evidence must survive
        // removal of domain metadata until physical cleanup is established.
        transaction.execute_unprepared(
            "CREATE TABLE media_object_write_intents (
                id UUID PRIMARY KEY NOT NULL,
                tenant_id UUID NOT NULL,
                object_key VARCHAR(768) NOT NULL UNIQUE,
                state VARCHAR(32) NOT NULL CHECK (state IN ('writing', 'written', 'cleanup_pending')),
                created_at TIMESTAMP WITH TIME ZONE NOT NULL,
                updated_at TIMESTAMP WITH TIME ZONE NOT NULL
            );
            CREATE INDEX idx_media_object_write_intents_state_updated
                ON media_object_write_intents (state, updated_at, id);"
        ).await?;
        transaction.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let transaction = manager.get_connection().begin().await?;
        if transaction
            .query_one_raw(sea_orm_migration::sea_orm::Statement::from_string(
                manager.get_database_backend(),
                "SELECT 1 FROM media_object_write_intents LIMIT 1".to_string(),
            ))
            .await?
            .is_some()
        {
            return Err(DbErr::Custom(
                "Cannot drop unresolved Media object write intents".to_string(),
            ));
        }
        transaction
            .execute_unprepared("DROP TABLE media_object_write_intents")
            .await?;
        transaction.commit().await
    }
}
