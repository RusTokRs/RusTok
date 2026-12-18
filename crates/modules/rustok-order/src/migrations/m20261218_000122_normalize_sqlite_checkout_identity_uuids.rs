use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

const TYPE_COLUMNS: [&str; 4] = [
    "checkout_operation_id",
    "source_cart_id",
    "payment_collection_id",
    "shipping_option_id",
];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DatabaseBackend::Sqlite {
            return Ok(());
        }

        // Acquire the write lock before changing any data. DDL, normalization, validation
        // and the replacement guards all roll back together if a UUID or binding is invalid.
        let txn = manager.get_connection().begin().await?;
        txn.execute_unprepared(
            "DROP TRIGGER order_checkout_identity_guard_insert;
             DROP TRIGGER order_checkout_identity_guard_update;
             DROP TRIGGER order_checkout_identity_result_guard_insert;",
        )
        .await?;

        let updates = TYPE_COLUMNS.map(|column| {
            // Leave malformed text unchanged rather than silently replacing it with NULL.
            // It will fail the post-conversion shape check below.
            format!(
                "{column} = CASE WHEN typeof({column}) = 'text'
                    AND length({column}) = 36
                    AND substr({column}, 9, 1) = '-'
                    AND substr({column}, 14, 1) = '-'
                    AND substr({column}, 19, 1) = '-'
                    AND substr({column}, 24, 1) = '-'
                  THEN COALESCE(unhex(replace({column}, '-', '')), {column})
                  ELSE {column}
                END"
            )
        });
        let text_rows = TYPE_COLUMNS.map(|column| format!("typeof({column}) = 'text'"));
        // Existing PRIMARY KEY and UNIQUE indexes remain active. Two different legacy
        // spellings of the same UUID must abort the migration rather than choose one row.
        txn.execute_unprepared(&format!(
            "UPDATE order_checkout_identities SET {} WHERE {}",
            updates.join(", "),
            text_rows.join(" OR "),
        ))
        .await?;

        let invalid = invalid_facts("identity");
        if txn
            .query_one_raw(Statement::from_string(
                DatabaseBackend::Sqlite,
                format!(
                    "SELECT 1 FROM order_checkout_identities AS identity WHERE {invalid} LIMIT 1"
                ),
            ))
            .await?
            .is_some()
        {
            txn.rollback().await?;
            return Err(DbErr::Migration(
                "SQLite checkout UUID normalization refused malformed or unbound Order identity facts"
                    .into(),
            ));
        }

        let invalid = invalid_facts("NEW");
        let validate = format!(
            "SELECT CASE WHEN {invalid}
                THEN RAISE(ABORT, 'invalid Order checkout UUID, owner binding, or hash facts') END;"
        );
        txn.execute_unprepared(&format!(
            "CREATE TRIGGER order_checkout_identity_guard_insert
             BEFORE INSERT ON order_checkout_identities
             FOR EACH ROW BEGIN
                 {validate}
             END;
             CREATE TRIGGER order_checkout_identity_guard_update
             BEFORE UPDATE ON order_checkout_identities
             FOR EACH ROW BEGIN
                 SELECT CASE WHEN
                     NEW.checkout_operation_id IS NOT OLD.checkout_operation_id
                     OR NEW.tenant_id IS NOT OLD.tenant_id
                     OR NEW.order_id IS NOT OLD.order_id
                     OR NEW.created_at IS NOT OLD.created_at
                     OR (OLD.source_cart_id IS NOT NULL AND NEW.source_cart_id IS NOT OLD.source_cart_id)
                     OR (OLD.payment_collection_id IS NOT NULL AND NEW.payment_collection_id IS NOT OLD.payment_collection_id)
                     OR (OLD.shipping_option_id IS NOT NULL AND NEW.shipping_option_id IS NOT OLD.shipping_option_id)
                     OR (OLD.snapshot_hash IS NOT NULL AND NEW.snapshot_hash IS NOT OLD.snapshot_hash)
                     OR (OLD.request_hash IS NOT NULL AND NEW.request_hash IS NOT OLD.request_hash)
                     THEN RAISE(ABORT, 'order checkout identity facts are immutable once recorded') END;
                 {validate}
             END;"
        ))
        .await?;
        txn.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() == DatabaseBackend::Sqlite {
            return Err(DbErr::Migration(
                "SQLite checkout UUID normalization is forward-only; restore the pre-upgrade backup to revert"
                    .into(),
            ));
        }
        Ok(())
    }
}

fn invalid_facts(row: &str) -> String {
    let invalid_uuid = |column: &str| {
        let id = format!("{row}.{column}");
        format!("(typeof({id}) <> 'blob' OR length({id}) <> 16 OR {id} = zeroblob(16))")
    };
    let required = ["checkout_operation_id", "tenant_id", "order_id"]
        .map(invalid_uuid)
        .join(" OR ");
    let optional = [
        "source_cart_id",
        "payment_collection_id",
        "shipping_option_id",
    ]
    .map(|column| format!("({row}.{column} IS NOT NULL AND {})", invalid_uuid(column)))
    .join(" OR ");
    format!(
        "{required} OR {optional}
         OR NOT EXISTS (
             SELECT 1 FROM orders
             WHERE orders.id = {row}.order_id AND orders.tenant_id = {row}.tenant_id
         )
         OR NOT (
             ({row}.snapshot_hash IS NULL AND {row}.request_hash IS NULL)
             OR (
                 typeof({row}.snapshot_hash) = 'text'
                 AND length({row}.snapshot_hash) BETWEEN 1 AND 128
                 AND {row}.snapshot_hash NOT GLOB '*[^0-9a-f]*'
                 AND typeof({row}.request_hash) = 'text'
                 AND length({row}.request_hash) = 64
                 AND {row}.request_hash NOT GLOB '*[^0-9a-f]*'
             )
         )"
    )
}
