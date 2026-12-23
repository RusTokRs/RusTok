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
                    .table(Alias::new("alloy_cron_cursors"))
                    .col(ColumnDef::new(Alias::new("tenant_id")).uuid().not_null())
                    .col(ColumnDef::new(Alias::new("script_id")).uuid().not_null())
                    .col(
                        ColumnDef::new(Alias::new("scheduled_at"))
                            .timestamp_with_time_zone()
                            .not_null(),
                    )
                    .col(ColumnDef::new(Alias::new("execution_id")).uuid().not_null())
                    .col(
                        ColumnDef::new(Alias::new("source_revision"))
                            .integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(Alias::new("claimed_at"))
                            .timestamp_with_time_zone()
                            .not_null(),
                    )
                    .col(ColumnDef::new(Alias::new("completed_at")).timestamp_with_time_zone())
                    .primary_key(
                        Index::create()
                            .col(Alias::new("tenant_id"))
                            .col(Alias::new("script_id")),
                    )
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Never erase an unresolved dispatch fence. Stop old and new workers
        // before rolling back even if no such claim currently exists.
        let pending = manager
            .get_connection()
            .query_one_raw(Statement::from_string(
                manager.get_database_backend(),
                "SELECT 1 FROM alloy_cron_cursors WHERE completed_at IS NULL LIMIT 1".to_owned(),
            ))
            .await?;
        if pending.is_some() {
            return Err(DbErr::Custom(
                "Alloy cron has unresolved execution claims".into(),
            ));
        }
        manager
            .drop_table(
                Table::drop()
                    .table(Alias::new("alloy_cron_cursors"))
                    .to_owned(),
            )
            .await
    }
}
