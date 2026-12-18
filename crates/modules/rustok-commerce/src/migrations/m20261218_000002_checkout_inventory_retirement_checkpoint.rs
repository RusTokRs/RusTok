//! Commerce checkpoint for a durable Inventory retirement without allocation.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::DatabaseBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let conn = manager.get_connection();
        let timestamp = match conn.get_database_backend() {
            DatabaseBackend::Postgres => "TIMESTAMP WITH TIME ZONE",
            DatabaseBackend::Sqlite => "DATETIME",
            _ => {
                return Err(DbErr::Migration(
                    "checkout retirement backend is unsupported".into(),
                ));
            }
        };
        // Retiring an intent says nothing about a physical allocation. Preserve
        // the existing lifecycle guards and reject physical fields on this path.
        conn.execute_unprepared(&format!(
            "ALTER TABLE checkout_inventory_reservations
             ADD COLUMN retired_unallocated_at {timestamp}
             CHECK (retired_unallocated_at IS NULL OR
                (status = 'planned' AND location_id IS NULL AND order_line_item_id IS NULL
                 AND released_at IS NULL AND consumed_at IS NULL))"
        ))
        .await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "checkout retirement checkpoints are forward-only".into(),
        ))
    }
}
