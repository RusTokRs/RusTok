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
ALTER TABLE marketplace_listings ADD COLUMN buyer_revision bigint NOT NULL DEFAULT 1 CHECK (buyer_revision > 0);
CREATE FUNCTION marketplace_listing_bump_buyer_revision() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    NEW.buyer_revision := OLD.buyer_revision;
    IF ROW(NEW.status, NEW.approval_status, NEW.published_at, NEW.current_terms_version)
        IS DISTINCT FROM ROW(OLD.status, OLD.approval_status, OLD.published_at, OLD.current_terms_version) THEN
        NEW.buyer_revision := OLD.buyer_revision + 1;
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER bump_buyer_revision BEFORE UPDATE ON marketplace_listings
FOR EACH ROW EXECUTE FUNCTION marketplace_listing_bump_buyer_revision();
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
                "DROP TRIGGER bump_buyer_revision ON marketplace_listings;
             DROP FUNCTION marketplace_listing_bump_buyer_revision();
             ALTER TABLE marketplace_listings DROP COLUMN buyer_revision;",
            )
            .await?;
        Ok(())
    }
}
