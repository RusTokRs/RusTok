//! Prevent SQLite REPLACE from deleting Blog parent rows and cascading children.
//!
//! The generic identity guard intentionally permits same-identity upserts on
//! relation/projection tables. Parent Blog posts and category membership rows
//! are different: SQLite REPLACE deletes the old row before inserting the new
//! one, which can cascade translations, tags, visibility, tokens, or category
//! assignments even when the identity tuple is unchanged. Canonical Blog
//! commands use UPDATE for these rows, so any conflicting INSERT is rejected.

use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::DatabaseBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() == DatabaseBackend::Sqlite {
            manager
                .get_connection()
                .execute_unprepared(
                    r#"
CREATE TRIGGER blog_posts_no_replace_guard
BEFORE INSERT ON blog_posts
FOR EACH ROW
WHEN EXISTS (
    SELECT 1 FROM blog_posts existing
    WHERE existing.id = NEW.id
       OR (existing.tenant_id = NEW.tenant_id AND existing.slug = NEW.slug)
)
BEGIN
    SELECT RAISE(ABORT, 'Blog posts cannot be replaced; use the canonical owner update');
END;
CREATE TRIGGER blog_categories_no_replace_guard
BEFORE INSERT ON blog_categories
FOR EACH ROW
WHEN EXISTS (
    SELECT 1 FROM blog_categories existing
    WHERE existing.id = NEW.id
)
BEGIN
    SELECT RAISE(ABORT, 'Blog categories cannot be replaced; use the canonical owner update');
END;
"#,
                )
                .await?;
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() == DatabaseBackend::Sqlite {
            manager
                .get_connection()
                .execute_unprepared(
                    "DROP TRIGGER IF EXISTS blog_posts_no_replace_guard; \
                     DROP TRIGGER IF EXISTS blog_categories_no_replace_guard;",
                )
                .await?;
        }
        Ok(())
    }
}
