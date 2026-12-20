use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub(super) struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        for sql in [
            "ALTER TABLE digital_key_financial_facts ADD COLUMN charged_back_minor BIGINT NOT NULL DEFAULT 0
             CHECK (charged_back_minor >= 0 AND charged_back_minor <= amount_minor - refunded_minor
                    AND (kind = 'capture' OR charged_back_minor = 0))",
            "CREATE TABLE digital_key_chargebacks (
                tenant_id UUID NOT NULL,
                id UUID NOT NULL,
                client_id UUID NOT NULL,
                capture_id UUID NOT NULL,
                dispute_id VARCHAR(128) NOT NULL CHECK (length(dispute_id) BETWEEN 1 AND 128),
                source_line VARCHAR(128) NOT NULL CHECK (length(source_line) BETWEEN 1 AND 128),
                debited_at BIGINT NOT NULL CHECK (debited_at > 0),
                recorded_at BIGINT NOT NULL CHECK (recorded_at > 0),
                currency VARCHAR(3) NOT NULL CHECK (length(currency) = 3 AND upper(currency) = currency),
                principal_minor BIGINT NOT NULL CHECK (principal_minor > 0),
                PRIMARY KEY (tenant_id, id),
                UNIQUE (tenant_id, client_id, dispute_id, source_line),
                UNIQUE (tenant_id, capture_id, dispute_id),
                FOREIGN KEY (tenant_id, capture_id) REFERENCES digital_key_financial_facts (tenant_id, id)
            )",
        ] {
            db.execute_unprepared(sql).await?;
        }
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "Digital Keys chargeback evidence cannot be dropped by rollback".into(),
        ))
    }
}
