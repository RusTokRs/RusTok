use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{DbBackend, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

// Keep the row identity separate from the position exposed to Translation.
// The identity is allocated before commit and is still used by owner-local
// writes that inspect earlier journal rows inside their transaction.
const UP: &str = "
    ALTER TABLE stock_location_translation_change_journal
        ADD COLUMN commit_position BIGINT CHECK (commit_position > 0);

    WITH ranked AS (
        SELECT change_seq, ROW_NUMBER() OVER (
            PARTITION BY tenant_id ORDER BY change_seq
        ) AS position
        FROM stock_location_translation_change_journal
    )
    UPDATE stock_location_translation_change_journal
    SET commit_position = ranked.position
    FROM ranked
    WHERE stock_location_translation_change_journal.change_seq = ranked.change_seq;

    CREATE UNIQUE INDEX uq_stock_location_translation_change_commit_position
        ON stock_location_translation_change_journal (tenant_id, commit_position);

    CREATE TABLE stock_location_translation_change_journal_heads (
        tenant_id UUID PRIMARY KEY NOT NULL,
        position BIGINT NOT NULL CHECK (position > 0)
    );

    INSERT INTO stock_location_translation_change_journal_heads (tenant_id, position)
        SELECT tenant_id, MAX(commit_position)
        FROM stock_location_translation_change_journal GROUP BY tenant_id;

    CREATE FUNCTION stock_location_assign_translation_commit_position() RETURNS trigger
    LANGUAGE plpgsql SET search_path FROM CURRENT AS $$
    DECLARE
        next_position BIGINT;
    BEGIN
        INSERT INTO stock_location_translation_change_journal_heads (tenant_id, position)
        VALUES (NEW.tenant_id, 1)
        ON CONFLICT (tenant_id) DO UPDATE
        SET position = stock_location_translation_change_journal_heads.position + 1
        RETURNING position INTO next_position;

        UPDATE stock_location_translation_change_journal
        SET commit_position = next_position
        WHERE change_seq = NEW.change_seq;
        RETURN NULL;
    END;
    $$;

    CREATE CONSTRAINT TRIGGER stock_location_assign_translation_commit_position
        AFTER INSERT ON stock_location_translation_change_journal
        DEFERRABLE INITIALLY DEFERRED
        FOR EACH ROW EXECUTE FUNCTION stock_location_assign_translation_commit_position();
";

const DOWN: &str = "
    DROP TRIGGER stock_location_assign_translation_commit_position ON stock_location_translation_change_journal;
    DROP FUNCTION stock_location_assign_translation_commit_position();
    DROP INDEX uq_stock_location_translation_change_commit_position;
    DROP TABLE stock_location_translation_change_journal_heads;
    ALTER TABLE stock_location_translation_change_journal DROP COLUMN commit_position;
";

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
