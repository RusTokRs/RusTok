use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, TransactionTrait};

use super::m20261218_000001_scope_checkout_inventory_cancellation_triggers::{
    sqlite_triggers, sqlite_triggers_with_fence,
};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        migrate_fence(manager, true).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        migrate_fence(manager, false).await
    }
}

async fn migrate_fence(manager: &SchemaManager<'_>, compensating: bool) -> Result<(), DbErr> {
    let backend = manager.get_database_backend();
    if !matches!(backend, DatabaseBackend::Postgres | DatabaseBackend::Sqlite) {
        return Ok(());
    }
    let txn = manager.get_connection().begin().await?;
    let admitted = if compensating {
        "((status = 'completed' AND stage = 'completed') OR (status = 'compensating' AND execution_admission = 'settling'))"
    } else {
        "(status = 'completed' AND stage = 'completed')"
    };
    match backend {
        DatabaseBackend::Postgres => {
            txn.execute_unprepared(&format!(
                "CREATE OR REPLACE FUNCTION checkout_inventory_cancellation_applied(
                    candidate_order UUID, candidate_tenant UUID, candidate_operation TEXT
                 ) RETURNS BOOLEAN LANGUAGE SQL VOLATILE AS $$
                    SELECT EXISTS (
                        SELECT 1 FROM checkout_operations
                        WHERE order_id = candidate_order AND tenant_id = candidate_tenant
                          AND id = candidate_operation::UUID
                          AND {admitted} AND inventory_cancelled_at IS NOT NULL
                    );
                 $$;"
            ))
            .await?;
        }
        DatabaseBackend::Sqlite => {
            let sql = if compensating {
                sqlite_triggers_with_fence(&format!(
                    r#"
         AND NOT EXISTS (
             SELECT 1 FROM checkout_operations
             WHERE order_id = NEW.id AND tenant_id = NEW.tenant_id
               AND (
                   lower(CAST(id AS TEXT)) = lower(json_extract(NEW.metadata, '$.checkout.operation_id'))
                   OR lower(hex(id)) = lower(replace(json_extract(NEW.metadata, '$.checkout.operation_id'), '-', ''))
               )
               AND {admitted} AND inventory_cancelled_at IS NOT NULL
         )"#
                ))
            } else {
                sqlite_triggers(true)
            };
            txn.execute_unprepared(&sql).await?;
        }
        _ => unreachable!(),
    }
    txn.commit().await
}
