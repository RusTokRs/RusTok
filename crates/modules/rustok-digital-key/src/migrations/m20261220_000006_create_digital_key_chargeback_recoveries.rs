use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub(super) struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        for sql in [
            "ALTER TABLE digital_key_chargebacks ADD COLUMN recovered_minor BIGINT NOT NULL DEFAULT 0
             CHECK (recovered_minor >= 0 AND recovered_minor <= principal_minor)",
            "CREATE TABLE digital_key_chargeback_recoveries (
                tenant_id UUID NOT NULL,
                id UUID NOT NULL,
                client_id UUID NOT NULL,
                chargeback_id UUID NOT NULL,
                source_event VARCHAR(128) NOT NULL CHECK (length(source_event) BETWEEN 1 AND 128),
                source_line VARCHAR(128) NOT NULL CHECK (length(source_line) BETWEEN 1 AND 128),
                credited_at BIGINT NOT NULL CHECK (credited_at > 0),
                recorded_at BIGINT NOT NULL CHECK (recorded_at > 0),
                currency VARCHAR(3) NOT NULL CHECK (length(currency) = 3 AND upper(currency) = currency),
                principal_minor BIGINT NOT NULL CHECK (principal_minor > 0),
                PRIMARY KEY (tenant_id, id),
                UNIQUE (tenant_id, client_id, source_event, source_line),
                FOREIGN KEY (tenant_id, chargeback_id) REFERENCES digital_key_chargebacks (tenant_id, id)
            )",
            "CREATE INDEX digital_key_chargeback_recoveries_parent
             ON digital_key_chargeback_recoveries (tenant_id, chargeback_id)",
        ] {
            db.execute_unprepared(sql).await?;
        }
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "Digital Keys chargeback recovery evidence cannot be dropped by rollback".into(),
        ))
    }
}
