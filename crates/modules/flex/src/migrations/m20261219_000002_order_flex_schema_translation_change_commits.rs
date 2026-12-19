use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{DbBackend, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

// Cursor positions already in circulation refer to change_seq. Preserve
// committed rows and assign a fresh value from the same sequence to each
// new row while the publishing tenant's commit fence is held.
const UP: &str = r#"
    LOCK TABLE flex_schema_translation_change_journal IN SHARE ROW EXCLUSIVE MODE;

    DO $$
    DECLARE
        seq regclass := pg_get_serial_sequence('flex_schema_translation_change_journal', 'change_seq');
        highwater bigint;
        sequence_last bigint;
        sequence_called boolean;
    BEGIN
        IF NOT EXISTS (
            SELECT 1 FROM pg_sequence
            WHERE seqrelid = seq AND seqincrement = 1 AND seqcache = 1 AND NOT seqcycle
        ) THEN
            RAISE EXCEPTION 'Flex schema translation journal requires an ascending, uncached sequence';
        END IF;

        SELECT MAX(change_seq) INTO highwater FROM flex_schema_translation_change_journal;
        IF highwater IS NOT NULL THEN
            EXECUTE format('SELECT last_value, is_called FROM %s', seq)
                INTO sequence_last, sequence_called;
            IF sequence_last < highwater OR (sequence_last = highwater AND NOT sequence_called) THEN
                RAISE EXCEPTION 'Flex schema translation journal sequence is behind its committed rows';
            END IF;
        END IF;
    END;
    $$;

    CREATE FUNCTION flex_order_schema_translation_change_commit() RETURNS trigger
    LANGUAGE plpgsql SET search_path = pg_catalog, pg_temp AS $$
    DECLARE
        updated_rows bigint;
    BEGIN
        PERFORM pg_advisory_xact_lock(
            hashtextextended('rustok:flex-schema-translation-commit:' || NEW.tenant_id::text, 0)
        );

        EXECUTE format(
            'UPDATE %I.%I SET change_seq = DEFAULT WHERE change_seq = $1 AND tenant_id = $2',
            TG_TABLE_SCHEMA, TG_TABLE_NAME
        ) USING NEW.change_seq, NEW.tenant_id;
        GET DIAGNOSTICS updated_rows = ROW_COUNT;
        IF updated_rows <> 1 THEN
            RAISE EXCEPTION 'Flex schema translation journal entry did not settle at commit';
        END IF;
        RETURN NULL;
    END;
    $$;

    CREATE CONSTRAINT TRIGGER flex_order_schema_translation_change_commit
        AFTER INSERT ON flex_schema_translation_change_journal
        DEFERRABLE INITIALLY DEFERRED
        FOR EACH ROW EXECUTE FUNCTION flex_order_schema_translation_change_commit();
"#;

const DOWN: &str = r#"
    DROP TRIGGER flex_order_schema_translation_change_commit ON flex_schema_translation_change_journal;
    DROP FUNCTION flex_order_schema_translation_change_commit();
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
