use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub(super) struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "CREATE TABLE accounting_document_fields (
                tenant_id UUID NOT NULL,
                journal_id UUID NOT NULL,
                values_json JSONB NOT NULL,
                updated_by UUID NOT NULL,
                updated_at BIGINT NOT NULL,
                PRIMARY KEY (tenant_id, journal_id),
                FOREIGN KEY (tenant_id, journal_id)
                    REFERENCES accounting_journal_transactions (tenant_id, id)
            )",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "Accounting document annotation data cannot be dropped by rollback".into(),
        ))
    }
}
