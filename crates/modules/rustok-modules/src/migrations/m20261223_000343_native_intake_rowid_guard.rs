use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // PostgreSQL has no SQLite-style REPLACE on an implicit rowid.
        // Its existing UPDATE/DELETE/TRUNCATE guards already protect intake.
        if SupportedBackend::new(manager.get_database_backend())? == SupportedBackend::Sqlite {
            manager.get_connection().execute_unprepared(
                "CREATE TRIGGER module_native_candidate_build_input_rowid_guard
                 BEFORE INSERT ON module_native_candidate_build_inputs
                 WHEN EXISTS (SELECT 1 FROM module_native_candidate_build_inputs existing WHERE existing.rowid = NEW.rowid)
                 BEGIN SELECT RAISE(ABORT, 'native candidate build intake rowid is immutable'); END"
            ).await?;
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "native candidate intake identity guard cannot be downgraded".into(),
        ))
    }
}
