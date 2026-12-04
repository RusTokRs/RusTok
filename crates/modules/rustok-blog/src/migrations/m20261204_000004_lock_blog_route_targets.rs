//! Serialize Blog-post route claims with target-post deletion.
//!
//! The conditional route target is not expressible as a normal foreign key
//! because the route table also stores targets owned by other modules. The
//! PostgreSQL trigger therefore takes a key-share lock on a Blog post before
//! accepting a route; this is the same post -> route lock order used by the
//! canonical delete service. SQLite serializes writers at the database level.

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
        if manager.get_database_backend() == DatabaseBackend::Postgres {
            manager
                .get_connection()
                .execute_unprepared(
                    r#"
CREATE OR REPLACE FUNCTION blog_post_routes_target_tenant_guard() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.target_kind = 'blog_post' THEN
        PERFORM 1
        FROM blog_posts post
        WHERE post.id = NEW.target_id AND post.tenant_id = NEW.tenant_id
        FOR KEY SHARE;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'Blog route target must belong to route tenant'
                USING ERRCODE = '23503';
        END IF;
    END IF;
    RETURN NEW;
END;
$$;
"#,
                )
                .await?;
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() == DatabaseBackend::Postgres {
            manager
                .get_connection()
                .execute_unprepared(
                    r#"
CREATE OR REPLACE FUNCTION blog_post_routes_target_tenant_guard() RETURNS trigger LANGUAGE plpgsql AS $$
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
"#,
                )
                .await?;
        }
        Ok(())
    }
}
