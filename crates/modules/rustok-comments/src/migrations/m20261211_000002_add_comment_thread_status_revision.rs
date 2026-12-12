use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        match manager.get_database_backend() {
            DatabaseBackend::Postgres | DatabaseBackend::Sqlite => {
                manager
                    .get_connection()
                    .execute_unprepared(
                        "ALTER TABLE comment_threads ADD COLUMN status_revision BIGINT NOT NULL DEFAULT 1 CHECK (status_revision > 0)",
                    )
                    .await?;
                Ok(())
            }
            backend => Err(DbErr::Custom(format!(
                "Thread status revision migration does not support {backend:?}"
            ))),
        }
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "Cannot discard the durable thread status revision authority".into(),
        ))
    }
}
