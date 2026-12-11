//! Permanent digest revision authority for blob GC and publication admission.
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        match SupportedBackend::new(manager.get_database_backend())? {
            SupportedBackend::Postgres => {
                db.execute_unprepared(
                    "LOCK TABLE module_artifact_blob_gc_candidates, module_artifact_blob_publication_reservations IN SHARE ROW EXCLUSIVE MODE NOWAIT;
                     CREATE TABLE module_artifact_blob_gc_revisions (
                         digest TEXT PRIMARY KEY,
                         last_revision BIGINT NOT NULL CHECK (last_revision >= 0)
                     )"
                ).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(
                    "CREATE TABLE module_artifact_blob_gc_revisions (
                         digest TEXT PRIMARY KEY NOT NULL,
                         last_revision INTEGER NOT NULL CHECK (typeof(last_revision) = 'integer' AND last_revision >= 0)
                     )"
                ).await?;
            }
        }
        // Only existing candidates have recoverable revision history. Old
        // workers must be drained before this cutover; removed legacy
        // candidate revisions cannot be reconstructed.
        db.execute_unprepared(
            "INSERT INTO module_artifact_blob_gc_revisions (digest, last_revision)
             SELECT digest, revision FROM module_artifact_blob_gc_candidates",
        )
        .await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "blob GC revision authority cannot be removed safely".into(),
        ))
    }
}
