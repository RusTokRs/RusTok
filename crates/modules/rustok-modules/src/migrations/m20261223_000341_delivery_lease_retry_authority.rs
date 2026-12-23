use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

/// No expired historical claim carries a verified retry declaration.
/// Stop old delivery workers before applying this migration.
#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let check = match SupportedBackend::new(manager.get_database_backend())? {
            SupportedBackend::Postgres => "",
            SupportedBackend::Sqlite => " CHECK (lease_retry_allowed IN (0, 1))",
        };
        for table in [
            "module_artifact_event_deliveries",
            "module_artifact_schedule_deliveries",
        ] {
            manager.get_connection().execute_unprepared(&format!(
                "ALTER TABLE {table} ADD COLUMN lease_retry_allowed BOOLEAN NOT NULL DEFAULT FALSE{check}"
            )).await?;
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "delivery lease retry authority cannot be safely downgraded".into(),
        ))
    }
}
