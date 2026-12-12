use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{DbBackend, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

const UP: &str = r#"
    LOCK TABLE product_variants IN SHARE ROW EXCLUSIVE MODE;

    -- An already retained deletion may have published an empty live edge.
    -- Reserve a strictly newer Pricing revision for its retirement.
    UPDATE pricing_base_price_revisions revision
    SET revision = revision.revision + 1
    WHERE EXISTS (
        SELECT 1 FROM product_variant_index_tombstones removed
        WHERE removed.variant_id = revision.variant_id
    ) AND NOT EXISTS (
        SELECT 1 FROM product_variants live WHERE live.id = revision.variant_id
    );

    CREATE FUNCTION pricing_advance_base_price_on_variant_lifecycle() RETURNS trigger
    LANGUAGE plpgsql SET search_path FROM CURRENT AS $$
    BEGIN
        IF TG_OP = 'DELETE' THEN
            -- Base prices cascade on delete and their trigger advances the
            -- counter. Otherwise the last published link may be a live empty
            -- edge, so deletion itself must advance the tracked counter.
            IF NOT EXISTS (
                SELECT 1 FROM prices p WHERE p.variant_id = OLD.id
                AND p.price_list_id IS NULL AND p.region_id IS NULL
                AND p.min_quantity IS NULL AND p.max_quantity IS NULL
            ) THEN
                UPDATE pricing_base_price_revisions SET revision = revision + 1
                WHERE variant_id = OLD.id;
            END IF;
            RETURN OLD;
        END IF;

        -- Reusing a retired UUID must also supersede its Index tombstone,
        -- even if the new live Variant still has no base price.
        UPDATE pricing_base_price_revisions SET revision = revision + 1
        WHERE variant_id = NEW.id;
        RETURN NEW;
    END;
    $$;

    CREATE TRIGGER pricing_advance_base_price_on_variant_delete
        BEFORE DELETE ON product_variants
        FOR EACH ROW EXECUTE FUNCTION pricing_advance_base_price_on_variant_lifecycle();
    CREATE TRIGGER pricing_advance_base_price_on_variant_insert
        AFTER INSERT ON product_variants
        FOR EACH ROW EXECUTE FUNCTION pricing_advance_base_price_on_variant_lifecycle();
"#;

const DOWN: &str = r#"
    DROP TRIGGER pricing_advance_base_price_on_variant_insert ON product_variants;
    DROP TRIGGER pricing_advance_base_price_on_variant_delete ON product_variants;
    DROP FUNCTION pricing_advance_base_price_on_variant_lifecycle();
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        let tx = manager.get_connection().begin().await?;
        tx.execute_unprepared(UP).await?;
        tx.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        // Never rewind committed Pricing revisions or acknowledged projections.
        let tx = manager.get_connection().begin().await?;
        tx.execute_unprepared(DOWN).await?;
        tx.commit().await
    }
}
