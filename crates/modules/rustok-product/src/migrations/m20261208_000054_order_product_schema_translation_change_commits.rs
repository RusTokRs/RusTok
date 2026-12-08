use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{DbBackend, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

// All active Product translation journals use the same tenant head at commit.
const JOURNALS: [(&str, &str); 6] = [
    (
        "product_attribute_translation_change_journal",
        "uq_product_tr_attr_commit_pos",
    ),
    (
        "product_attribute_schema_translation_change_journal",
        "uq_product_tr_attr_schema_commit_pos",
    ),
    (
        "product_category_form_translation_change_journal",
        "uq_product_tr_category_form_commit_pos",
    ),
    (
        "product_attribute_value_translation_change_journal",
        "uq_product_tr_attr_value_commit_pos",
    ),
    (
        "product_variant_attribute_value_translation_change_journal",
        "uq_product_tr_variant_attr_value_commit_pos",
    ),
    (
        "product_category_seo_translation_change_journal",
        "uq_product_tr_category_seo_commit_pos",
    ),
];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        let transaction = manager.get_connection().begin().await?;
        // Acquire every DDL lock before seeding the shared heads.
        let tables = JOURNALS.map(|(table, _)| table).join(", ");
        transaction
            .execute_unprepared(&format!("LOCK TABLE {tables} IN ACCESS EXCLUSIVE MODE"))
            .await?;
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
        // Keep the shared head and allocator for the other Product streams.
        transaction.commit().await
    }
}
