//! A lease is diagnostic, not authority to replay a side-effectful build.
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
        let backend = SupportedBackend::new(manager.get_database_backend())?;
        let db = manager.get_connection();
        // Preserve all preexisting rows and exact claim IDs. No reset, new
        // claim, or fabricated terminal evidence is authorized by migration.
        let invalid = |difference: &str| {
            let immutable = [
                "request_id",
                "tenant_id",
                "project_id",
                "idempotency_key",
                "attempt",
            ]
            .map(|column| format!("OLD.{column} {difference} NEW.{column}"))
            .join(" OR ");
            format!(
                "({immutable})
                 OR (OLD.status='queued' AND NEW.status NOT IN ('queued','running'))
                 OR (OLD.status='running' AND NEW.status NOT IN ('running','completed'))
                 OR (OLD.status='completed' AND NEW.status<>'completed')
                 OR (OLD.status='running' AND NEW.status='running' AND
                     (OLD.execution_claim_id {difference} NEW.execution_claim_id OR OLD.revision {difference} NEW.revision))
                 OR (OLD.status<>NEW.status AND NEW.revision<>OLD.revision+1)"
            )
        };
        match backend {
            SupportedBackend::Postgres => {
                let invalid = invalid("IS DISTINCT FROM");
                db.execute_unprepared(&format!("CREATE FUNCTION module_build_execution_fence_guard() RETURNS TRIGGER LANGUAGE plpgsql AS $$
                    BEGIN
                      IF TG_OP='DELETE' THEN
                        IF OLD.status IN ('running','completed') THEN RAISE EXCEPTION 'module build execution evidence is retained'; END IF;
                        RETURN OLD;
                      END IF;
                      IF ({invalid}) THEN RAISE EXCEPTION 'module build execution fence cannot be replaced'; END IF;
                      RETURN NEW;
                    END $$;
                    CREATE TRIGGER module_build_execution_fence_guard BEFORE UPDATE OR DELETE ON module_build_requests
                    FOR EACH ROW EXECUTE FUNCTION module_build_execution_fence_guard()")).await?;
            }
            SupportedBackend::Sqlite => {
                let invalid = invalid("IS NOT");
                db.execute_unprepared(&format!("CREATE TRIGGER module_build_execution_fence_guard
                    BEFORE UPDATE ON module_build_requests
                    WHEN ({invalid}) OR OLD.rowid IS NOT NEW.rowid
                    BEGIN SELECT RAISE(ABORT, 'module build execution fence cannot be replaced'); END")).await?;
                db.execute_unprepared("CREATE TRIGGER module_build_execution_delete_guard
                    BEFORE DELETE ON module_build_requests WHEN OLD.status IN ('running','completed')
                    BEGIN SELECT RAISE(ABORT, 'module build execution evidence is retained'); END").await?;
                // REPLACE may skip DELETE triggers when recursive_triggers is
                // off. Treat duplicate protected identities like DO NOTHING,
                // preserving the owner's existing submission CAS/replay path.
                db.execute_unprepared("CREATE TRIGGER module_build_execution_insert_guard
                    BEFORE INSERT ON module_build_requests
                    WHEN EXISTS (SELECT 1 FROM module_build_requests old
                        WHERE old.status IN ('running','completed') AND
                        (old.rowid=NEW.rowid OR old.request_id=NEW.request_id OR
                        (old.tenant_id=NEW.tenant_id AND old.project_id=NEW.project_id AND old.idempotency_key=NEW.idempotency_key)))
                    BEGIN SELECT RAISE(IGNORE); END").await?;
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "module build execution fence cannot be downgraded to lease-based replay".into(),
        ))
    }
}
