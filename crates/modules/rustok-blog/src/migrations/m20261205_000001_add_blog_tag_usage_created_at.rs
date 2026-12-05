//! Preserve Taxonomy's immutable tag creation timestamp in Blog's local read projection.
//!
//! Blog's no-provider fallback is intentionally read-only and may not query the
//! Taxonomy tables. The usage projection therefore carries the canonical created_at
//! value so degraded reads remain deterministic instead of inventing Utc::now().

use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(Iden)]
enum BlogTagUsage {
    #[iden = "blog_tag_usage"]
    Table,
    #[iden = "tenant_id"]
    TenantId,
    #[iden = "tag_id"]
    TagId,
    #[iden = "created_at"]
    CreatedAt,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table(BlogTagUsage::Table)
                    .add_column(
                        ColumnDef::new(BlogTagUsage::CreatedAt)
                            .timestamp_with_time_zone()
                            .not_null()
                            // SQLite rejects non-constant defaults when adding a
                            // column. Existing rows are immediately backfilled from
                            // Taxonomy below; Blog writes always provide this value.
                            .default(Expr::value("1970-01-01T00:00:00+00:00")),
                    )
                    .to_owned(),
            )
            .await?;

        let backfill_sql = match manager.get_database_backend() {
            DatabaseBackend::Postgres => {
                r#"
UPDATE blog_tag_usage AS usage_row
SET created_at = taxonomy_terms.created_at
FROM taxonomy_terms
WHERE taxonomy_terms.tenant_id = usage_row.tenant_id
  AND taxonomy_terms.id = usage_row.tag_id;
"#
            }
            DatabaseBackend::Sqlite => {
                r#"
UPDATE blog_tag_usage
SET created_at = (
    SELECT taxonomy_terms.created_at
    FROM taxonomy_terms
    WHERE taxonomy_terms.tenant_id = blog_tag_usage.tenant_id
      AND taxonomy_terms.id = blog_tag_usage.tag_id
)
WHERE EXISTS (
    SELECT 1
    FROM taxonomy_terms
    WHERE taxonomy_terms.tenant_id = blog_tag_usage.tenant_id
      AND taxonomy_terms.id = blog_tag_usage.tag_id
);
"#
            }
            _ => {
                return Err(DbErr::Migration(
                    "Unsupported Blog tag usage timestamp backend".into(),
                ));
            }
        };

        manager
            .get_connection()
            .execute_unprepared(backfill_sql)
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table(BlogTagUsage::Table)
                    .drop_column(BlogTagUsage::CreatedAt)
                    .to_owned(),
            )
            .await
    }
}
