use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        match manager.get_database_backend() {
            DatabaseBackend::Postgres | DatabaseBackend::Sqlite => {}
            backend => {
                return Err(DbErr::Custom(format!(
                    "Forum topic covers do not support {backend:?}"
                )));
            }
        }

        let connection = manager.get_connection();
        connection
            .execute_unprepared(
                "ALTER TABLE forum_attachment_relations ADD COLUMN is_topic_cover BOOLEAN NOT NULL DEFAULT FALSE CHECK (NOT is_topic_cover OR (target_kind = 'topic' AND usage = 'attachment'))",
            )
            .await?;
        connection
            .execute_unprepared(
                "CREATE UNIQUE INDEX uq_forum_attachment_topic_cover ON forum_attachment_relations (tenant_id, target_kind, target_id, locale) WHERE is_topic_cover",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let connection = manager.get_connection();
        if connection
            .query_one_raw(Statement::from_string(
                manager.get_database_backend(),
                "SELECT 1 FROM forum_attachment_relations WHERE is_topic_cover LIMIT 1".to_string(),
            ))
            .await?
            .is_some()
        {
            return Err(DbErr::Custom(
                "Clear Forum topic covers through the owner before rolling back".to_string(),
            ));
        }
        connection
            .execute_unprepared("DROP INDEX uq_forum_attachment_topic_cover")
            .await?;
        connection
            .execute_unprepared("ALTER TABLE forum_attachment_relations DROP COLUMN is_topic_cover")
            .await?;
        Ok(())
    }
}
