use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{DbBackend, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

const UP: &str = r#"
    LOCK TABLE flex_attached_translation_change_journal,
               flex_standalone_translation_change_journal IN SHARE ROW EXCLUSIVE MODE;

    DO $$
    DECLARE
        journal regclass;
        seq regclass;
        highwater bigint;
        sequence_last bigint;
        sequence_called boolean;
    BEGIN
        FOREACH journal IN ARRAY ARRAY[
            'flex_attached_translation_change_journal'::regclass,
            'flex_standalone_translation_change_journal'::regclass
        ] LOOP
            seq := pg_get_serial_sequence(journal::text, 'change_seq');
            IF NOT EXISTS (
                SELECT 1 FROM pg_sequence
                WHERE seqrelid = seq AND seqincrement = 1 AND seqcache = 1 AND NOT seqcycle
            ) THEN
                RAISE EXCEPTION 'Flex value translation journal % requires an ascending sequence with CACHE 1', journal;
            END IF;
            EXECUTE format('SELECT MAX(change_seq) FROM %s', journal) INTO highwater;
            IF highwater IS NOT NULL THEN
                EXECUTE format('SELECT last_value, is_called FROM %s', seq)
                    INTO sequence_last, sequence_called;
                IF sequence_last < highwater OR (sequence_last = highwater AND NOT sequence_called) THEN
                    RAISE EXCEPTION 'Flex value translation journal % sequence is behind its committed rows', journal;
                END IF;
            END IF;
        END LOOP;
    END;
    $$;

    CREATE FUNCTION flex_order_value_translation_change_commit() RETURNS trigger
    LANGUAGE plpgsql SET search_path = pg_catalog, pg_temp AS $$
    DECLARE
        updated_rows bigint;
    BEGIN
        -- Schema changes can also create entry changes in the same transaction.
        -- Use the existing schema-copy tenant fence for all Flex journals.
        PERFORM pg_advisory_xact_lock(
            hashtextextended('rustok:flex-schema-translation-commit:' || NEW.tenant_id::text, 0)
        );

        EXECUTE format(
            'UPDATE %I.%I SET change_seq = DEFAULT WHERE change_seq = $1 AND tenant_id = $2',
            TG_TABLE_SCHEMA, TG_TABLE_NAME
        ) USING NEW.change_seq, NEW.tenant_id;
        GET DIAGNOSTICS updated_rows = ROW_COUNT;
        IF updated_rows <> 1 THEN
            RAISE EXCEPTION 'Flex value translation journal % entry did not settle at commit', TG_TABLE_NAME;
        END IF;
        RETURN NULL;
    END;
    $$;

    CREATE CONSTRAINT TRIGGER flex_order_attached_translation_change_commit
        AFTER INSERT ON flex_attached_translation_change_journal
        DEFERRABLE INITIALLY DEFERRED
        FOR EACH ROW EXECUTE FUNCTION flex_order_value_translation_change_commit();

    CREATE CONSTRAINT TRIGGER flex_order_standalone_translation_change_commit
        AFTER INSERT ON flex_standalone_translation_change_journal
        DEFERRABLE INITIALLY DEFERRED
        FOR EACH ROW EXECUTE FUNCTION flex_order_value_translation_change_commit();
"#;

const DOWN: &str = r#"
    DROP TRIGGER flex_order_attached_translation_change_commit ON flex_attached_translation_change_journal;
    DROP TRIGGER flex_order_standalone_translation_change_commit ON flex_standalone_translation_change_journal;
    DROP FUNCTION flex_order_value_translation_change_commit();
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
