use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub(super) struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(
            "ALTER TABLE accounting_journal_transactions
             ADD COLUMN document_operation_type VARCHAR(64)
             CHECK (document_operation_type IS NULL OR length(document_operation_type) BETWEEN 1 AND 64)",
        ).await?;
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "Accounting journal source operations cannot be dropped by rollback".into(),
        ))
    }
}
