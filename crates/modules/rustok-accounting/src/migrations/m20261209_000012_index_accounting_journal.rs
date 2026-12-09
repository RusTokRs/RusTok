use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub(super) struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            "CREATE INDEX IF NOT EXISTS accounting_journal_posted
             ON accounting_journal_transactions (tenant_id, posted_at DESC, id DESC)",
        )
        .await?;
        db.execute_unprepared(
            "CREATE INDEX IF NOT EXISTS accounting_journal_source
             ON accounting_journal_transactions (tenant_id, document_id, posted_at DESC, id DESC)",
        )
        .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared("DROP INDEX IF EXISTS accounting_journal_source")
            .await?;
        db.execute_unprepared("DROP INDEX IF EXISTS accounting_journal_posted")
            .await?;
        Ok(())
    }
}
