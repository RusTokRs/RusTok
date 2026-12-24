//! Reviewed revision fences for registry release governance and owner transfer.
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
        // The release already has a permanent authority revision witness.
        // Only owner bindings need their own monotonic revision.
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared("ALTER TABLE registry_module_owners ADD COLUMN revision BIGINT NOT NULL DEFAULT 1 CHECK (revision > 0)").await?;
                db.execute_unprepared("CREATE FUNCTION registry_owner_revision_guard() RETURNS TRIGGER LANGUAGE plpgsql AS $$
                    BEGIN
                      IF TG_OP = 'DELETE' THEN RAISE EXCEPTION 'registry owner binding is permanent'; END IF;
                      IF TG_OP = 'INSERT' THEN
                        IF NEW.revision <> 1 THEN RAISE EXCEPTION 'invalid initial owner revision'; END IF;
                        RETURN NEW;
                      END IF;
                      IF NEW.slug IS DISTINCT FROM OLD.slug THEN RAISE EXCEPTION 'registry owner slug is immutable'; END IF;
                      IF NEW.owner_principal::jsonb IS DISTINCT FROM OLD.owner_principal::jsonb THEN
                        IF OLD.revision = 9223372036854775807 OR NEW.revision <> OLD.revision + 1 THEN RAISE EXCEPTION 'owner change must advance revision'; END IF;
                      ELSIF NEW.revision <> OLD.revision THEN RAISE EXCEPTION 'owner revision cannot change without a transfer';
                      END IF;
                      RETURN NEW;
                    END $$").await?;
                db.execute_unprepared("CREATE TRIGGER registry_owner_revision_guard BEFORE INSERT OR UPDATE OR DELETE ON registry_module_owners FOR EACH ROW EXECUTE FUNCTION registry_owner_revision_guard()").await?;
                db.execute_unprepared("CREATE FUNCTION registry_review_receipt_revision_guard() RETURNS TRIGGER LANGUAGE plpgsql AS $$ BEGIN IF NEW.expected_revision IS DISTINCT FROM OLD.expected_revision THEN RAISE EXCEPTION 'registry review receipt revision is immutable'; END IF; RETURN NEW; END $$").await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared("ALTER TABLE registry_module_owners ADD COLUMN revision INTEGER NOT NULL DEFAULT 1 CHECK (typeof(revision) = 'integer' AND revision > 0)").await?;
                db.execute_unprepared("CREATE TRIGGER registry_owner_revision_insert BEFORE INSERT ON registry_module_owners WHEN NEW.revision <> 1 OR EXISTS (SELECT 1 FROM registry_module_owners WHERE slug = NEW.slug) BEGIN SELECT RAISE(ABORT, 'invalid initial owner binding'); END").await?;
                db.execute_unprepared("CREATE TRIGGER registry_owner_revision_update BEFORE UPDATE ON registry_module_owners WHEN NEW.slug IS NOT OLD.slug OR (NEW.owner_principal IS NOT OLD.owner_principal AND (OLD.revision = 9223372036854775807 OR NEW.revision <> OLD.revision + 1)) OR (NEW.owner_principal IS OLD.owner_principal AND NEW.revision <> OLD.revision) BEGIN SELECT RAISE(ABORT, 'owner revision must match transfer'); END").await?;
                db.execute_unprepared("CREATE TRIGGER registry_owner_revision_delete BEFORE DELETE ON registry_module_owners BEGIN SELECT RAISE(ABORT, 'registry owner binding is permanent'); END").await?;
            }
        }
        // Preserve historic receipts without inventing their reviewed revision.
        // A missing revision can never authorize a new reviewed command replay.
        for table in [
            "registry_release_yank_operations",
            "registry_release_unyank_operations",
            "registry_owner_transfer_operations",
        ] {
            match backend {
                SupportedBackend::Postgres => {
                    db.execute_unprepared(&format!(
                        "ALTER TABLE {table} ADD COLUMN expected_revision BIGINT"
                    ))
                    .await?;
                    db.execute_unprepared(&format!("ALTER TABLE {table} ADD CONSTRAINT {table}_review_revision CHECK (expected_revision IS NOT NULL AND expected_revision > 0 AND expected_revision < 9223372036854775807) NOT VALID")).await?;
                    db.execute_unprepared(&format!("CREATE TRIGGER review_revision_immutable BEFORE UPDATE OF expected_revision ON {table} FOR EACH ROW EXECUTE FUNCTION registry_review_receipt_revision_guard()")).await?;
                }
                SupportedBackend::Sqlite => {
                    db.execute_unprepared(&format!("ALTER TABLE {table} ADD COLUMN expected_revision INTEGER CHECK (expected_revision IS NULL OR (typeof(expected_revision) = 'integer' AND expected_revision > 0 AND expected_revision < 9223372036854775807))")).await?;
                    db.execute_unprepared(&format!("CREATE TRIGGER {table}_review_required BEFORE INSERT ON {table} WHEN NEW.expected_revision IS NULL BEGIN SELECT RAISE(ABORT, 'registry receipt requires reviewed revision'); END")).await?;
                    db.execute_unprepared(&format!("CREATE TRIGGER {table}_review_immutable BEFORE UPDATE OF expected_revision ON {table} WHEN NEW.expected_revision IS NOT OLD.expected_revision BEGIN SELECT RAISE(ABORT, 'registry receipt revision is immutable'); END")).await?;
                }
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "registry review revisions cannot be discarded safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::Database;

    #[tokio::test]
    async fn sqlite_guard_preserves_legacy_receipts_and_prevents_binding_aba() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE registry_module_owners (slug TEXT PRIMARY KEY, owner_principal TEXT NOT NULL); INSERT INTO registry_module_owners VALUES ('sample','a'); CREATE TABLE registry_release_yank_operations (operation_id TEXT PRIMARY KEY); INSERT INTO registry_release_yank_operations VALUES ('legacy'); CREATE TABLE registry_release_unyank_operations (operation_id TEXT PRIMARY KEY); CREATE TABLE registry_owner_transfer_operations (operation_id TEXT PRIMARY KEY);").await.unwrap();
        Migration.up(&SchemaManager::new(&db)).await.unwrap();
        for invalid in [
            "UPDATE registry_module_owners SET owner_principal='b' WHERE slug='sample'",
            "UPDATE registry_module_owners SET revision=2 WHERE slug='sample'",
            "DELETE FROM registry_module_owners WHERE slug='sample'",
            "INSERT OR REPLACE INTO registry_module_owners VALUES ('sample','b',1)",
            "INSERT INTO registry_release_yank_operations (operation_id) VALUES ('missing')",
            "UPDATE registry_release_yank_operations SET expected_revision=1 WHERE operation_id='legacy'",
        ] {
            assert!(db.execute_unprepared(invalid).await.is_err(), "{invalid}");
        }
        db.execute_unprepared("UPDATE registry_module_owners SET owner_principal='b', revision=2 WHERE slug='sample'; UPDATE registry_module_owners SET owner_principal='a', revision=3 WHERE slug='sample'; INSERT INTO registry_owner_transfer_operations VALUES ('new',2)").await.unwrap();
        assert!(db.execute_unprepared("UPDATE registry_module_owners SET owner_principal='c', revision=2 WHERE slug='sample'").await.is_err());
    }
}
