use sea_orm_migration::{
    prelude::*,
    sea_orm::{ConnectionTrait, Statement},
};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(Alias::new("alloy_cron_reviews"))
                    .col(ColumnDef::new(Alias::new("tenant_id")).uuid().not_null())
                    .col(ColumnDef::new(Alias::new("execution_id")).uuid().not_null())
                    .col(ColumnDef::new(Alias::new("script_id")).uuid().not_null())
                    .col(
                        ColumnDef::new(Alias::new("scheduled_at"))
                            .timestamp_with_time_zone()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(Alias::new("source_revision"))
                            .integer()
                            .not_null(),
                    )
                    .col(ColumnDef::new(Alias::new("actor_id")).uuid().not_null())
                    .col(ColumnDef::new(Alias::new("evidence")).text().not_null())
                    .col(
                        ColumnDef::new(Alias::new("closed_at"))
                            .timestamp_with_time_zone()
                            .not_null(),
                    )
                    .primary_key(
                        Index::create()
                            .col(Alias::new("tenant_id"))
                            .col(Alias::new("execution_id")),
                    )
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Decisions are immutable audit evidence, even after the cursor advances.
        let existing = manager
            .get_connection()
            .query_one_raw(Statement::from_string(
                manager.get_database_backend(),
                "SELECT 1 FROM alloy_cron_reviews LIMIT 1".to_owned(),
            ))
            .await?;
        if existing.is_some() {
            return Err(DbErr::Custom(
                "Alloy cron review evidence must be preserved".into(),
            ));
        }
        manager
            .drop_table(
                Table::drop()
                    .table(Alias::new("alloy_cron_reviews"))
                    .to_owned(),
            )
            .await
    }
}
