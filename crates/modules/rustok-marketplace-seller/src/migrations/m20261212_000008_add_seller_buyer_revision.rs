use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DbBackend};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        manager.get_connection().execute_unprepared(
            r#"
ALTER TABLE marketplace_sellers ADD COLUMN buyer_revision bigint NOT NULL DEFAULT 1 CHECK (buyer_revision > 0);
CREATE FUNCTION marketplace_seller_bump_buyer_revision() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    NEW.buyer_revision := OLD.buyer_revision;
    IF NEW.status IS DISTINCT FROM OLD.status THEN
        NEW.buyer_revision := OLD.buyer_revision + 1;
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER bump_buyer_revision BEFORE UPDATE ON marketplace_sellers
FOR EACH ROW EXECUTE FUNCTION marketplace_seller_bump_buyer_revision();
"#,
        ).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        manager
            .get_connection()
            .execute_unprepared(
                "DROP TRIGGER bump_buyer_revision ON marketplace_sellers;
             DROP FUNCTION marketplace_seller_bump_buyer_revision();
             ALTER TABLE marketplace_sellers DROP COLUMN buyer_revision;",
            )
            .await?;
        Ok(())
    }
}
