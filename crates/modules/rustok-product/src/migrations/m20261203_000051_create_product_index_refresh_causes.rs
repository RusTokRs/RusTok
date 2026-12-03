use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::DatabaseBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DatabaseBackend::Postgres {
            return Err(DbErr::Custom(
                "Product Index refresh causes require PostgreSQL".into(),
            ));
        }
        manager
            .get_connection()
            .execute_unprepared(
                r#"
CREATE TABLE product_index_refresh_causes (
    root_event_id UUID PRIMARY KEY CHECK (root_event_id <> '00000000-0000-0000-0000-000000000000'),
    tenant_id UUID NOT NULL CHECK (tenant_id <> '00000000-0000-0000-0000-000000000000'),
    product_id UUID NOT NULL CHECK (product_id <> '00000000-0000-0000-0000-000000000000'),
    variant_id UUID CHECK (variant_id <> '00000000-0000-0000-0000-000000000000'),
    actor_id UUID CHECK (actor_id <> '00000000-0000-0000-0000-000000000000')
);

CREATE FUNCTION rustok_product_reject_index_refresh_cause_mutation()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION 'Product Index refresh causes are append-only';
END;
$$;

CREATE TRIGGER trg_product_index_refresh_causes_immutable
BEFORE UPDATE OR DELETE ON product_index_refresh_causes
FOR EACH ROW EXECUTE FUNCTION rustok_product_reject_index_refresh_cause_mutation();
"#,
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "DROP TABLE product_index_refresh_causes;
                 DROP FUNCTION rustok_product_reject_index_refresh_cause_mutation()",
            )
            .await?;
        Ok(())
    }
}
