//! Preserve Blog storage identities across direct SQL and owner commands.
//! A tenant-scoped FK checks the destination, not whether an existing identity
//! was silently transferred. SQLite's child-side triggers also cannot observe
//! a parent tenant change. This cutover refuses inconsistent existing links;
//! it never guesses which tenant owns a damaged row.

use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

#[derive(DeriveMigrationName)]
pub struct Migration;

// Only Blog-owned tables are touched. The final field is the existing-row
// lookup for SQLite REPLACE, which otherwise bypasses UPDATE triggers.
const IDENTITIES: &[(&str, &[&str], &str)] = &[
    (
        "blog_posts",
        &["id", "tenant_id"],
        "existing.id = NEW.id OR (existing.tenant_id = NEW.tenant_id AND existing.slug = NEW.slug)",
    ),
    (
        "blog_categories",
        &["id", "tenant_id"],
        "existing.id = NEW.id",
    ),
    (
        "blog_post_translations",
        &["id", "post_id", "locale"],
        "existing.id = NEW.id OR (existing.post_id = NEW.post_id AND existing.locale = NEW.locale)",
    ),
    (
        "blog_preview_tokens",
        &["id", "tenant_id", "post_id", "token"],
        "existing.id = NEW.id OR existing.token = NEW.token",
    ),
    (
        "blog_post_routes",
        &["tenant_id", "source_route"],
        "existing.tenant_id = NEW.tenant_id AND existing.source_route = NEW.source_route",
    ),
    (
        "blog_post_channel_visibility",
        &["id", "tenant_id", "post_id", "channel_slug"],
        "existing.id = NEW.id OR (existing.tenant_id = NEW.tenant_id AND existing.post_id = NEW.post_id AND existing.channel_slug = NEW.channel_slug)",
    ),
    (
        "blog_post_tags",
        &["tenant_id", "post_id", "tag_id"],
        "existing.post_id = NEW.post_id AND existing.tag_id = NEW.tag_id",
    ),
    (
        "blog_tag_usage",
        &["tenant_id", "tag_id"],
        "existing.tenant_id = NEW.tenant_id AND existing.tag_id = NEW.tag_id",
    ),
    (
        "blog_comment_projection_deliveries",
        &[
            "event_id",
            "tenant_id",
            "comment_id",
            "post_id",
            "delta",
            "projection_revision",
            "processed_at",
        ],
        "existing.event_id = NEW.event_id",
    ),
];

async fn validate_existing_links(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let db = manager.get_connection();
    let backend = manager.get_database_backend();
    // The PostgreSQL baseline already validates these relationships with
    // composite foreign keys. SQLite used child-side triggers only.
    if backend != DatabaseBackend::Sqlite {
        return Ok(());
    }
    for (child, parent, key, nullable) in [
        ("blog_posts", "blog_categories", "category_id", true),
        (
            "blog_post_channel_visibility",
            "blog_posts",
            "post_id",
            false,
        ),
        ("blog_post_tags", "blog_posts", "post_id", false),
        ("blog_preview_tokens", "blog_posts", "post_id", false),
        (
            "blog_comment_projection_deliveries",
            "blog_posts",
            "post_id",
            false,
        ),
    ] {
        let non_null = if nullable {
            format!("child.{key} IS NOT NULL AND ")
        } else {
            String::new()
        };
        let row = db
            .query_one_raw(Statement::from_string(
                backend,
                format!(
                    "SELECT COUNT(*) AS invalid_count FROM {child} child \
                     WHERE {non_null}NOT EXISTS (SELECT 1 FROM {parent} parent \
                     WHERE parent.id = child.{key} AND parent.tenant_id = child.tenant_id)"
                ),
            ))
            .await?
            .ok_or_else(|| DbErr::Migration("Blog identity preflight returned no row".into()))?;
        if row.try_get::<i64>("", "invalid_count")? != 0 {
            return Err(DbErr::Migration(format!(
                "Blog identity migration blocked: inconsistent {child} tenant relation"
            )));
        }
    }
    Ok(())
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = manager.get_database_backend();
        validate_existing_links(manager).await?;
        for &(table, columns, replacement_key) in IDENTITIES {
            let trigger = format!("{table}_identity_guard");
            let sql = match backend {
                DatabaseBackend::Postgres => {
                    let changed = columns
                        .iter()
                        .map(|column| format!("NEW.{column} IS DISTINCT FROM OLD.{column}"))
                        .collect::<Vec<_>>()
                        .join(" OR ");
                    format!(
                        r#"
CREATE FUNCTION {trigger}() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF {changed} THEN
        RAISE EXCEPTION 'Blog identity is immutable' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER {trigger}
BEFORE UPDATE ON {table}
FOR EACH ROW EXECUTE FUNCTION {trigger}();
"#
                    )
                }
                DatabaseBackend::Sqlite => {
                    let changed = columns
                        .iter()
                        .map(|column| format!("NEW.{column} IS NOT OLD.{column}"))
                        .collect::<Vec<_>>()
                        .join(" OR ");
                    let rebound = columns
                        .iter()
                        .map(|column| format!("NEW.{column} IS NOT existing.{column}"))
                        .collect::<Vec<_>>()
                        .join(" OR ");
                    format!(
                        r#"
CREATE TRIGGER {trigger}
BEFORE UPDATE ON {table}
FOR EACH ROW WHEN {changed}
BEGIN
    SELECT RAISE(ABORT, 'Blog identity is immutable');
END;
CREATE TRIGGER {trigger}_insert
BEFORE INSERT ON {table}
FOR EACH ROW WHEN EXISTS (
    SELECT 1 FROM {table} existing
    WHERE ({replacement_key}) AND ({rebound})
)
BEGIN
    SELECT RAISE(ABORT, 'Blog identity is immutable');
END;
"#
                    )
                }
                _ => return Err(DbErr::Migration("Unsupported Blog identity backend".into())),
            };
            db.execute_unprepared(&sql).await?;
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        for &(table, _, _) in IDENTITIES {
            let trigger = format!("{table}_identity_guard");
            let sql = match manager.get_database_backend() {
                DatabaseBackend::Postgres => format!(
                    "DROP TRIGGER IF EXISTS {trigger} ON {table}; \
                     DROP FUNCTION IF EXISTS {trigger}();"
                ),
                DatabaseBackend::Sqlite => format!(
                    "DROP TRIGGER IF EXISTS {trigger}; \
                     DROP TRIGGER IF EXISTS {trigger}_insert;"
                ),
                _ => return Err(DbErr::Migration("Unsupported Blog identity backend".into())),
            };
            db.execute_unprepared(&sql).await?;
        }
        Ok(())
    }
}
