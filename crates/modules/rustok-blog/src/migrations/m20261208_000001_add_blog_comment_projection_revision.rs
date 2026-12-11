//! Move the comment projection generation to its Blog-owned parent row.
//! Stop old projection workers before applying this migration and restart only
//! with the new binary: old writers do not advance the new parent generation.

use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::ConnectionTrait;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let connection = manager.get_connection();
        connection.execute_unprepared(
            "ALTER TABLE blog_posts ADD COLUMN comment_projection_revision BIGINT NOT NULL DEFAULT 0 CHECK (comment_projection_revision >= 0)"
        ).await?;
        connection
            .execute_unprepared(
                r#"
UPDATE blog_posts
SET comment_projection_revision = COALESCE((
    SELECT MAX(delivery.projection_revision)
    FROM blog_comment_projection_deliveries AS delivery
    WHERE delivery.tenant_id = blog_posts.tenant_id
      AND delivery.post_id = blog_posts.id
), 0)
"#,
            )
            .await?;
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "Blog comment projection generation cannot be downgraded without losing reconciliation fences".into()
        ))
    }
}
