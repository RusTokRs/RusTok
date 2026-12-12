use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub(super) struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "CREATE TABLE digital_key_unit_disclosures (
                tenant_id UUID NOT NULL, id UUID NOT NULL, unit_id UUID NOT NULL,
                disclosed_by UUID NOT NULL, disclosed_at BIGINT NOT NULL,
                PRIMARY KEY (tenant_id, id),
                FOREIGN KEY (tenant_id, unit_id) REFERENCES digital_key_units (tenant_id, id)
            )",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "Digital key unit disclosure history cannot be dropped by rollback".into(),
        ))
    }
}
