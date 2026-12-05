//! Ensure Blog-owned redirect rows cannot target another tenant's Blog post.
//!
//! `blog_post_routes` also stores routes owned by other modules, so a normal
//! foreign key cannot express the conditional Blog-post target relationship.
//! This migration validates existing rows and enforces the Blog target case
//! for both direct SQL and the route owner.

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
            "SELECT COUNT(*) AS invalid_count FROM blog_post_routes route \
             WHERE route.target_kind = 'blog_post' AND NOT EXISTS ( \
                 SELECT 1 FROM blog_posts post \
                 WHERE post.id = route.target_id AND post.tenant_id = route.tenant_id \
             )",
        ))
        .await?
        .ok_or_else(|| DbErr::Migration("Blog route target preflight returned no row".into()))?;
    if row.try_get::<i64>("", "invalid_count")? != 0 {
        return Err(DbErr::Migration(
            "Blog route target migration blocked: a Blog redirect points outside its tenant".into(),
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
CREATE FUNCTION blog_post_routes_target_tenant_guard() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.target_kind = 'blog_post' AND NOT EXISTS (
        SELECT 1 FROM blog_posts post
        WHERE post.id = NEW.target_id AND post.tenant_id = NEW.tenant_id
    ) THEN
        RAISE EXCEPTION 'Blog route target must belong to route tenant'
            USING ERRCODE = '23503';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER blog_post_routes_target_tenant_guard
BEFORE INSERT OR UPDATE OF tenant_id, target_kind, target_id ON blog_post_routes
FOR EACH ROW EXECUTE FUNCTION blog_post_routes_target_tenant_guard();
"#
            }
            DatabaseBackend::Sqlite => {
                r#"
CREATE TRIGGER blog_post_routes_target_tenant_guard_insert
BEFORE INSERT ON blog_post_routes
FOR EACH ROW
WHEN NEW.target_kind = 'blog_post' AND NOT EXISTS (
    SELECT 1 FROM blog_posts post
    WHERE post.id = NEW.target_id AND post.tenant_id = NEW.tenant_id
)
BEGIN
    SELECT RAISE(ABORT, 'Blog route target must belong to route tenant');
END;
CREATE TRIGGER blog_post_routes_target_tenant_guard_update
BEFORE UPDATE OF tenant_id, target_kind, target_id ON blog_post_routes
FOR EACH ROW
WHEN NEW.target_kind = 'blog_post' AND NOT EXISTS (
    SELECT 1 FROM blog_posts post
    WHERE post.id = NEW.target_id AND post.tenant_id = NEW.tenant_id
)
BEGIN
    SELECT RAISE(ABORT, 'Blog route target must belong to route tenant');
END;
"#
            }
            _ => {
                return Err(DbErr::Migration(
                    "Unsupported Blog route target backend".into(),
                ));
            }
        };
        manager.get_connection().execute_unprepared(sql).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let sql = match manager.get_database_backend() {
            DatabaseBackend::Postgres => {
                "DROP TRIGGER IF EXISTS blog_post_routes_target_tenant_guard ON blog_post_routes; \
                 DROP FUNCTION IF EXISTS blog_post_routes_target_tenant_guard();"
            }
            DatabaseBackend::Sqlite => {
                "DROP TRIGGER IF EXISTS blog_post_routes_target_tenant_guard_insert; \
                 DROP TRIGGER IF EXISTS blog_post_routes_target_tenant_guard_update;"
            }
            _ => {
                return Err(DbErr::Migration(
                    "Unsupported Blog route target backend".into(),
                ));
            }
        };
        manager.get_connection().execute_unprepared(sql).await?;
        Ok(())
    }
}
