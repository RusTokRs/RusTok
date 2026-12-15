//! An undelivered maintenance approval must never authorize a stop indefinitely.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let timestamp = match SupportedBackend::new(manager.get_database_backend())? {
            SupportedBackend::Postgres => "TIMESTAMPTZ",
            SupportedBackend::Sqlite => "TEXT",
        };
        // The storage check also fences an older reconciler that might not
        // yet cap its claim by the signed deadline. Leave already-issued
        // dispatches untouched so they can still record the exact exit.
        let db = manager.get_connection();
        db.execute_unprepared(&format!(
            "ALTER TABLE module_static_native_drain_authorizations
             ADD COLUMN decision_expires_at {timestamp} NULL
                 CHECK (decision_expires_at IS NULL OR dispatch_expires_at IS NULL
                        OR dispatch_expires_at <= decision_expires_at)"
        ))
        .await?;
        db.execute_unprepared(
            "UPDATE module_static_native_drain_authorizations
             SET decision_expires_at = '1970-01-01T00:00:00Z' WHERE dispatch_key IS NULL",
        )
        .await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "removing native maintenance expiry would revive old approvals".into(),
        ))
    }
}
