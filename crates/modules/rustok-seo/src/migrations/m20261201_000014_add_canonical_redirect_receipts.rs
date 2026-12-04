use sea_orm::DatabaseBackend;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let mut table = Table::create();
        table
            .table(Alias::new("seo_canonical_redirect_receipts"))
            .col(ColumnDef::new(Alias::new("tenant_id")).uuid().not_null())
            .col(
                ColumnDef::new(Alias::new("source_event_id"))
                    .uuid()
                    .not_null(),
            )
            .col(
                ColumnDef::new(Alias::new("created_at"))
                    .timestamp_with_time_zone()
                    .not_null()
                    .default(Expr::current_timestamp()),
            )
            .primary_key(
                Index::create()
                    .col(Alias::new("tenant_id"))
                    .col(Alias::new("source_event_id")),
            );
        // Match the SEO owner's existing PostgreSQL tenant FK policy.
        if manager.get_database_backend() == DatabaseBackend::Postgres {
            table.foreign_key(
                ForeignKey::create()
                    .name("fk_seo_canonical_redirect_receipts_tenant")
                    .from(
                        Alias::new("seo_canonical_redirect_receipts"),
                        Alias::new("tenant_id"),
                    )
                    .to(Alias::new("tenants"), Alias::new("id"))
                    .on_delete(ForeignKeyAction::Cascade),
            );
        }
        manager.create_table(table.to_owned()).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(
                Table::drop()
                    .table(Alias::new("seo_canonical_redirect_receipts"))
                    .to_owned(),
            )
            .await
    }
}
