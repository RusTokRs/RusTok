//! Refresh the PostgreSQL function on databases that already recorded the cascade migration.

use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend};

use crate::m20261203_000006_fence_rbac_tenant_parent_cascades::POSTGRES_CASCADE_FUNCTION;

pub(crate) const NAME: &str = "m20261210_000002_refresh_rbac_parent_cascade_function";

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        match manager.get_database_backend() {
            DatabaseBackend::Postgres => {
                // CREATE OR REPLACE retains the OID used by all existing
                // triggers. Do not recreate triggers or modify any data.
                manager
                    .get_connection()
                    .execute_unprepared(POSTGRES_CASCADE_FUNCTION)
                    .await?;
                Ok(())
            }
            // The original SQLite trigger never referenced the retired columns.
            DatabaseBackend::Sqlite => Ok(()),
            _ => Err(DbErr::Migration(
                "unsupported RBAC parent cascade function database".into(),
            )),
        }
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "RBAC cascade repair cannot restore the invalid PostgreSQL function".into(),
        ))
    }
}
