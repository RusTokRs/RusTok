use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{DbBackend, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

// Use the primary Product journal's tenant head as the single lock and
// allocator for all three streams. Each stream still exposes its own cursor.
const JOURNALS: [(&str, &str); 2] = [
    (
        "product_variant_translation_change_journal",
        "uq_product_variant_translation_commit_position",
    ),
    (
        "product_image_translation_change_journal",
        "uq_product_image_translation_commit_position",
    ),
];

const CREATE_ALLOCATOR: &str = "
    CREATE FUNCTION product_assign_child_translation_commit_position() RETURNS trigger
    LANGUAGE plpgsql SET search_path FROM CURRENT AS $$
    DECLARE
        next_position BIGINT;
    BEGIN
        INSERT INTO product_translation_change_journal_heads (tenant_id, position)
        VALUES (NEW.tenant_id, 1)
        ON CONFLICT (tenant_id) DO UPDATE
        SET position = product_translation_change_journal_heads.position + 1
        RETURNING position INTO next_position;

        EXECUTE format(
            'UPDATE %I.%I SET commit_position = $1 WHERE change_seq = $2',
            TG_TABLE_SCHEMA, TG_TABLE_NAME
        ) USING next_position, NEW.change_seq;
        RETURN NULL;
    END;
    $$;
";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        let transaction = manager.get_connection().begin().await?;
        // Acquire both DDL locks before seeding the shared tenant heads.
        transaction
            .execute_unprepared(
                "LOCK TABLE product_variant_translation_change_journal,
                            product_image_translation_change_journal IN ACCESS EXCLUSIVE MODE",
            )
            .await?;
        transaction.execute_unprepared(CREATE_ALLOCATOR).await?;
        for (table, index) in JOURNALS {
            transaction
                .execute_unprepared(&format!(
                    "
                    ALTER TABLE {table}
                        ADD COLUMN commit_position BIGINT CHECK (commit_position > 0);

                    WITH ranked AS (
                        SELECT change_seq, ROW_NUMBER() OVER (
                            PARTITION BY tenant_id ORDER BY change_seq
                        ) AS position
                        FROM {table}
                    )
                    UPDATE {table}
                    SET commit_position = ranked.position
                    FROM ranked
                    WHERE {table}.change_seq = ranked.change_seq;

                    CREATE UNIQUE INDEX {index} ON {table} (tenant_id, commit_position);

                    INSERT INTO product_translation_change_journal_heads (tenant_id, position)
                        SELECT tenant_id, MAX(commit_position) FROM {table} GROUP BY tenant_id
                    ON CONFLICT (tenant_id) DO UPDATE
                    SET position = GREATEST(
                        product_translation_change_journal_heads.position, EXCLUDED.position
                    );

                    CREATE CONSTRAINT TRIGGER product_assign_child_translation_commit_position
                        AFTER INSERT ON {table}
                        DEFERRABLE INITIALLY DEFERRED
                        FOR EACH ROW EXECUTE FUNCTION product_assign_child_translation_commit_position();
                    "
                ))
                .await?;
        }
        transaction.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        let transaction = manager.get_connection().begin().await?;
        for (table, index) in JOURNALS {
            transaction
                .execute_unprepared(&format!(
                    "
                    DROP TRIGGER product_assign_child_translation_commit_position ON {table};
                    DROP INDEX {index};
                    ALTER TABLE {table} DROP COLUMN commit_position;
                    "
                ))
                .await?;
        }
        // Never rewind the shared head: primary Product writers may have
        // committed using it while this migration was active.
        transaction
            .execute_unprepared("DROP FUNCTION product_assign_child_translation_commit_position();")
            .await?;
        transaction.commit().await
    }
}
