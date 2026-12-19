use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub(super) struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        for sql in [
            "CREATE TABLE digital_key_financial_facts (
                tenant_id UUID NOT NULL,
                id UUID NOT NULL,
                client_id UUID NOT NULL,
                invoice_id UUID NOT NULL,
                line_id VARCHAR(128) NOT NULL,
                kind VARCHAR(7) NOT NULL CHECK (kind IN ('capture','refund')),
                source_event VARCHAR(128) NOT NULL,
                source_line VARCHAR(128) NOT NULL,
                occurred_at BIGINT NOT NULL CHECK (occurred_at > 0),
                recorded_at BIGINT NOT NULL CHECK (recorded_at > 0),
                currency VARCHAR(3) NOT NULL CHECK (length(currency) = 3 AND upper(currency) = currency),
                amount_minor BIGINT NOT NULL CHECK (amount_minor > 0),
                quantity INTEGER,
                capture_id UUID,
                refunded_minor BIGINT NOT NULL DEFAULT 0 CHECK (refunded_minor >= 0 AND refunded_minor <= amount_minor),
                PRIMARY KEY (tenant_id, id),
                UNIQUE (tenant_id, client_id, kind, source_event, source_line),
                FOREIGN KEY (tenant_id, invoice_id, line_id) REFERENCES digital_key_lines(tenant_id, invoice_id, line_id),
                FOREIGN KEY (tenant_id, capture_id) REFERENCES digital_key_financial_facts(tenant_id, id),
                CHECK ((kind='capture' AND capture_id IS NULL AND quantity IS NOT NULL AND quantity BETWEEN 1 AND 500)
                    OR (kind='refund' AND capture_id IS NOT NULL AND quantity IS NULL AND refunded_minor=0))
            )",
            "CREATE UNIQUE INDEX digital_key_one_capture_per_line
             ON digital_key_financial_facts (tenant_id, invoice_id, line_id) WHERE kind='capture'",
            "CREATE INDEX digital_key_financial_receipt_page
             ON digital_key_financial_facts (tenant_id, invoice_id, occurred_at DESC, id DESC)",
        ] {
            db.execute_unprepared(sql).await?;
        }
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "Digital Keys financial evidence cannot be dropped by rollback".into(),
        ))
    }
}
