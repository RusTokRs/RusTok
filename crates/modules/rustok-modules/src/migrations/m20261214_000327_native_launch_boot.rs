//! Add the paused successor receipt to installations that already applied launch authorization.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let timestamp = match SupportedBackend::new(manager.get_database_backend())? {
            SupportedBackend::Postgres => "TIMESTAMPTZ",
            SupportedBackend::Sqlite => "TEXT",
        };
        let db = manager.get_connection();
        db.execute_unprepared(
            "ALTER TABLE module_static_native_launch_authorizations ADD COLUMN booted_pid BIGINT",
        )
        .await?;
        db.execute_unprepared(&format!(
            "ALTER TABLE module_static_native_launch_authorizations
                ADD COLUMN booted_at {timestamp} CONSTRAINT module_native_launch_boot_valid CHECK (
                    (booted_pid IS NULL AND booted_at IS NULL)
                    OR (booted_pid IS NOT NULL AND booted_at IS NOT NULL
                        AND booted_pid BETWEEN 1 AND 4294967295 AND dispatch_key IS NOT NULL
                        AND booted_at < dispatch_expires_at)
                )"
        ))
        .await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "native launch boot receipts cannot be discarded implicitly".into(),
        ))
    }
}
