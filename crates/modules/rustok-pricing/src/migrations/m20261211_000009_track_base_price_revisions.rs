use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DbBackend, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

const UP: &str = r#"
    LOCK TABLE prices IN SHARE ROW EXCLUSIVE MODE;

    CREATE TABLE pricing_base_price_revisions (
        variant_id UUID PRIMARY KEY,
        revision BIGINT NOT NULL CHECK (revision > 0)
    );

    INSERT INTO pricing_base_price_revisions (variant_id, revision)
        SELECT DISTINCT variant_id, 1 FROM prices
        WHERE price_list_id IS NULL AND region_id IS NULL
          AND min_quantity IS NULL AND max_quantity IS NULL;

    CREATE FUNCTION pricing_advance_base_price_revision() RETURNS trigger
    LANGUAGE plpgsql AS $$
    DECLARE
        before_variant UUID;
        after_variant UUID;
    BEGIN
        IF TG_OP = 'UPDATE' AND ROW(
            OLD.id, OLD.variant_id, OLD.price_list_id, OLD.region_id,
            OLD.min_quantity, OLD.max_quantity, OLD.currency_code, OLD.channel_id,
            OLD.channel_slug, OLD.amount_decimal, OLD.compare_at_amount_decimal
        ) IS NOT DISTINCT FROM ROW(
            NEW.id, NEW.variant_id, NEW.price_list_id, NEW.region_id,
            NEW.min_quantity, NEW.max_quantity, NEW.currency_code, NEW.channel_id,
            NEW.channel_slug, NEW.amount_decimal, NEW.compare_at_amount_decimal
        ) THEN
            RETURN NULL;
        END IF;

        IF TG_OP <> 'INSERT' AND OLD.price_list_id IS NULL AND OLD.region_id IS NULL
           AND OLD.min_quantity IS NULL AND OLD.max_quantity IS NULL THEN
            before_variant := OLD.variant_id;
        END IF;
        IF TG_OP <> 'DELETE' AND NEW.price_list_id IS NULL AND NEW.region_id IS NULL
           AND NEW.min_quantity IS NULL AND NEW.max_quantity IS NULL THEN
            after_variant := NEW.variant_id;
        END IF;

        -- An untracked SKU is at revision 1. The first change advances it to 2.
        -- Keep counters even when the last price, or the Product Variant, is deleted.
        INSERT INTO pricing_base_price_revisions (variant_id, revision)
            SELECT DISTINCT variant_id, 2 FROM unnest(ARRAY[before_variant, after_variant]) AS ids(variant_id)
            WHERE variant_id IS NOT NULL ORDER BY variant_id
        ON CONFLICT (variant_id) DO UPDATE
            SET revision = pricing_base_price_revisions.revision + 1;
        RETURN NULL;
    END;
    $$;

    CREATE TRIGGER prices_advance_base_price_revision
        AFTER INSERT OR UPDATE OR DELETE ON prices
        FOR EACH ROW EXECUTE FUNCTION pricing_advance_base_price_revision();
"#;

const DOWN: &str = r#"
    DROP TRIGGER prices_advance_base_price_revision ON prices;
    DROP FUNCTION pricing_advance_base_price_revision();
    DROP TABLE pricing_base_price_revisions;
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        let transaction = manager.get_connection().begin().await?;
        transaction.execute_unprepared(UP).await?;
        transaction.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        let transaction = manager.get_connection().begin().await?;
        transaction.execute_unprepared(DOWN).await?;
        transaction.commit().await
    }
}
