use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub(super) struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared(
            "CREATE TABLE digital_key_settlements (
                tenant_id UUID NOT NULL,
                capture_id UUID NOT NULL,
                client_id UUID NOT NULL,
                payout_id VARCHAR(128) NOT NULL CHECK (length(payout_id) BETWEEN 1 AND 128),
                payout_line VARCHAR(128) NOT NULL CHECK (length(payout_line) BETWEEN 1 AND 128),
                settled_at BIGINT NOT NULL CHECK (settled_at > 0),
                recorded_at BIGINT NOT NULL CHECK (recorded_at > 0),
                currency VARCHAR(3) NOT NULL CHECK (length(currency) = 3 AND upper(currency) = currency),
                gross_minor BIGINT NOT NULL CHECK (gross_minor > 0),
                provider_fee_minor BIGINT NOT NULL CHECK (provider_fee_minor >= 0),
                marketplace_fee_minor BIGINT NOT NULL CHECK (marketplace_fee_minor >= 0),
                net_minor BIGINT NOT NULL CHECK (net_minor >= 0),
                PRIMARY KEY (tenant_id, capture_id),
                UNIQUE (tenant_id, client_id, payout_id, payout_line),
                FOREIGN KEY (tenant_id, capture_id) REFERENCES digital_key_financial_facts (tenant_id, id),
                CHECK (CASE WHEN provider_fee_minor <= gross_minor
                                  AND marketplace_fee_minor <= gross_minor - provider_fee_minor
                           THEN net_minor = gross_minor - provider_fee_minor - marketplace_fee_minor
                           ELSE FALSE END)
            )",
        ).await?;
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "Digital Keys settlement evidence cannot be dropped by rollback".into(),
        ))
    }
}
