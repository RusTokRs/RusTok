use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "ALTER TABLE digital_key_invoices ADD COLUMN sales_channel VARCHAR(128)
                 CHECK (sales_channel IS NULL OR (
                   length(sales_channel) BETWEEN 1 AND 128 AND sales_channel=trim(sales_channel)
                 ))",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "Digital key sales attribution cannot be dropped by rollback".into(),
        ))
    }
}
