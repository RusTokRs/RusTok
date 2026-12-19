use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub(super) struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            "CREATE TABLE digital_key_posting_queue (
                id UUID PRIMARY KEY NOT NULL,
                tenant_id UUID NOT NULL REFERENCES tenants(id),
                operation VARCHAR(7) NOT NULL CHECK (operation IN ('receive','issue')),
                document_id UUID NOT NULL,
                initiated_by UUID,
                due_at BIGINT NOT NULL,
                lease_token UUID,
                lease_until BIGINT,
                journal_id UUID,
                last_outcome VARCHAR(40),
                terminal BOOLEAN NOT NULL DEFAULT FALSE,
                UNIQUE (tenant_id, operation, document_id),
                CHECK ((lease_token IS NULL) = (lease_until IS NULL)),
                CHECK (journal_id IS NULL OR terminal)
            )",
        )
        .await?;
        db.execute_unprepared(
            "CREATE INDEX digital_key_posting_queue_due
             ON digital_key_posting_queue (due_at, id) WHERE terminal = FALSE",
        )
        .await?;
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "Digital Keys posting history cannot be dropped by rollback".into(),
        ))
    }
}
