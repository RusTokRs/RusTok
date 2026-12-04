//! Require Blog-owned route aliases to be removed before deleting their post.
//!
//! Route rows can point at other modules, so only the Blog-post target case is
//! guarded. The canonical delete service removes aliases in the same transaction
//! before deleting the post; direct SQL must preserve the same order.

use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

#[derive(DeriveMigrationName)]
pub struct Migration;

async fn validate_existing_targets(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let backend = manager.get_database_backend();
    let row = manager
        .get_connection()
        .query_one_raw(Statement::from_string(
            backend,
            r#"
SELECT COUNT(*) AS invalid_count
FROM blog_post_routes route
WHERE route.target_kind = 'blog_post'
  AND NOT EXISTS (
      SELECT 1 FROM blog_posts post
      WHERE post.id = route.target_id AND post.tenant_id = route.tenant_id
  )
"#,
        ))
        .await?
        .ok_or_else(|| DbErr::Migration("Blog route target preflight returned no row".into()))?;
    if row.try_get::<i64>("", "invalid_count")? != 0 {
        return Err(DbErr::Migration(
            "Blog route delete migration blocked: a Blog redirect points outside its tenant".into(),
        ));
    }
    Ok(())
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() == DatabaseBackend::Postgres {
            manager
                .get_connection()
                .execute_unprepared(
                    r#"
LOCK TABLE blog_posts IN SHARE ROW EXCLUSIVE MODE;
LOCK TABLE blog_post_routes IN SHARE ROW EXCLUSIVE MODE;
"#,
                )
                .await?;
        }
        validate_existing_targets(manager).await?;
        let sql = match manager.get_database_backend() {
            DatabaseBackend::Postgres => {
                r#"
CREATE FUNCTION blog_posts_route_delete_guard() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM blog_post_routes route
        WHERE route.tenant_id = OLD.tenant_id
          AND route.target_kind = 'blog_post'
          AND route.target_id = OLD.id
    ) THEN
        RAISE EXCEPTION 'Blog post routes must be removed before deleting the post'
            USING ERRCODE = '23503';
    END IF;
    RETURN OLD;
END;
$$;
CREATE TRIGGER blog_posts_route_delete_guard
BEFORE DELETE ON blog_posts
FOR EACH ROW EXECUTE FUNCTION blog_posts_route_delete_guard();
"#
            }
            DatabaseBackend::Sqlite => {
                r#"
CREATE TRIGGER blog_posts_route_delete_guard
BEFORE DELETE ON blog_posts
FOR EACH ROW
WHEN EXISTS (
    SELECT 1 FROM blog_post_routes route
    WHERE route.tenant_id = OLD.tenant_id
      AND route.target_kind = 'blog_post'
      AND route.target_id = OLD.id
)
BEGIN
    SELECT RAISE(ABORT, 'Blog post routes must be removed before deleting the post');
END;
"#
            }
            _ => {
                return Err(DbErr::Migration(
                    "Unsupported Blog route delete backend".into(),
                ));
            }
        };
        manager.get_connection().execute_unprepared(sql).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let sql = match manager.get_database_backend() {
            DatabaseBackend::Postgres => {
                "DROP TRIGGER IF EXISTS blog_posts_route_delete_guard ON blog_posts; \
                 DROP FUNCTION IF EXISTS blog_posts_route_delete_guard();"
            }
            DatabaseBackend::Sqlite => "DROP TRIGGER IF EXISTS blog_posts_route_delete_guard;",
            _ => {
                return Err(DbErr::Migration(
                    "Unsupported Blog route delete backend".into(),
                ));
            }
        };
        manager.get_connection().execute_unprepared(sql).await?;
        Ok(())
    }
}
