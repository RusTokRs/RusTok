//! Permanent preparation attempts for the legacy digest-path CAS cutover.
//! Verification is not publication: all these allocations remain non-serving.
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE TABLE module_artifact_blob_cutover_copies (
    generation_id UUID PRIMARY KEY REFERENCES module_artifact_blob_generations(generation_id),
    digest TEXT NOT NULL REFERENCES module_artifact_blob_gc_revisions(digest),
    size_bytes BIGINT NOT NULL CHECK (size_bytes>=0),
    reserved_at TIMESTAMPTZ NOT NULL,
    verified_at TIMESTAMPTZ NULL CHECK (verified_at>=reserved_at)
);
CREATE UNIQUE INDEX module_blob_cutover_verified_digest
    ON module_artifact_blob_cutover_copies(digest) WHERE verified_at IS NOT NULL;
CREATE FUNCTION module_blob_cutover_copy_guard()
RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
    IF TG_OP='INSERT' OR TG_OP='UPDATE' THEN
        IF NOT EXISTS (
            SELECT 1 FROM module_artifact_blob_generations g
            WHERE g.generation_id=NEW.generation_id AND g.digest=NEW.digest
              AND g.storage_key='module-artifact/objects/platform/generations/' || NEW.generation_id::text
              AND g.state='reserved'
        ) OR EXISTS (
            SELECT 1 FROM module_artifact_blob_generations g
            WHERE g.digest=NEW.digest AND g.state='published'
        ) OR EXISTS (
            SELECT 1 FROM module_artifact_blob_gc_candidates c
            WHERE c.digest=NEW.digest AND c.state='deleting'
        ) THEN
            RAISE EXCEPTION 'legacy CAS copy lacks reserved physical authority' USING ERRCODE='23514';
        END IF;
        IF TG_OP='INSERT' THEN
            IF NEW.verified_at IS NULL THEN RETURN NEW; END IF;
        ELSIF ROW(NEW.generation_id,NEW.digest,NEW.size_bytes,NEW.reserved_at)
                IS NOT DISTINCT FROM ROW(OLD.generation_id,OLD.digest,OLD.size_bytes,OLD.reserved_at)
            AND OLD.verified_at IS NULL AND NEW.verified_at IS NOT NULL THEN
            RETURN NEW;
        END IF;
    END IF;
    RAISE EXCEPTION 'legacy CAS copy evidence is permanent' USING ERRCODE='23514';
END $$;
CREATE TRIGGER module_blob_cutover_copy_guard
BEFORE INSERT OR UPDATE OR DELETE ON module_artifact_blob_cutover_copies
FOR EACH ROW EXECUTE FUNCTION module_blob_cutover_copy_guard();
CREATE TRIGGER module_blob_cutover_copy_truncate_guard
BEFORE TRUNCATE ON module_artifact_blob_cutover_copies
FOR EACH STATEMENT EXECUTE FUNCTION module_blob_cutover_copy_guard();

CREATE FUNCTION module_blob_cutover_copy_nonserving_guard()
RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
    IF NEW.state='published' AND EXISTS (
        SELECT 1 FROM module_artifact_blob_cutover_copies c
        WHERE c.generation_id=NEW.generation_id
    ) THEN
        RAISE EXCEPTION 'legacy CAS copy requires coordinated storage cutover before publication'
            USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_blob_cutover_copy_nonserving_guard
BEFORE UPDATE ON module_artifact_blob_generations
FOR EACH ROW EXECUTE FUNCTION module_blob_cutover_copy_nonserving_guard();
"#;

const SQLITE: &str = r#"
CREATE TABLE module_artifact_blob_cutover_copies (
    generation_id TEXT PRIMARY KEY NOT NULL REFERENCES module_artifact_blob_generations(generation_id),
    digest TEXT NOT NULL REFERENCES module_artifact_blob_gc_revisions(digest),
    size_bytes INTEGER NOT NULL CHECK (typeof(size_bytes)='integer' AND size_bytes>=0),
    reserved_at TEXT NOT NULL,
    verified_at TEXT NULL CHECK (verified_at>=reserved_at)
);
CREATE UNIQUE INDEX module_blob_cutover_verified_digest
    ON module_artifact_blob_cutover_copies(digest) WHERE verified_at IS NOT NULL;
CREATE TRIGGER module_blob_cutover_copy_insert_guard
BEFORE INSERT ON module_artifact_blob_cutover_copies
WHEN NEW.verified_at IS NOT NULL
 OR EXISTS (SELECT 1 FROM module_artifact_blob_cutover_copies c WHERE c.generation_id=NEW.generation_id)
 OR NOT EXISTS (
    SELECT 1 FROM module_artifact_blob_generations g
    WHERE g.generation_id=NEW.generation_id AND g.digest=NEW.digest
      AND g.storage_key='module-artifact/objects/platform/generations/' || NEW.generation_id
      AND g.state='reserved'
 )
 OR EXISTS (
    SELECT 1 FROM module_artifact_blob_generations g
    WHERE g.digest=NEW.digest AND g.state='published'
 )
 OR EXISTS (
    SELECT 1 FROM module_artifact_blob_gc_candidates c
    WHERE c.digest=NEW.digest AND c.state='deleting'
 )
BEGIN SELECT RAISE(ABORT,'legacy CAS copy lacks reserved physical authority'); END;
CREATE TRIGGER module_blob_cutover_copy_update_guard
BEFORE UPDATE ON module_artifact_blob_cutover_copies
WHEN NEW.generation_id IS NOT OLD.generation_id OR NEW.digest IS NOT OLD.digest
 OR NEW.size_bytes IS NOT OLD.size_bytes OR NEW.reserved_at IS NOT OLD.reserved_at
 OR OLD.verified_at IS NOT NULL OR NEW.verified_at IS NULL
 OR EXISTS (
    SELECT 1 FROM module_artifact_blob_cutover_copies c
    WHERE c.digest=NEW.digest AND c.verified_at IS NOT NULL
      AND c.generation_id<>NEW.generation_id
 )
 OR NOT EXISTS (
    SELECT 1 FROM module_artifact_blob_generations g
    WHERE g.generation_id=NEW.generation_id AND g.digest=NEW.digest
      AND g.storage_key='module-artifact/objects/platform/generations/' || NEW.generation_id
      AND g.state='reserved'
 )
 OR EXISTS (
    SELECT 1 FROM module_artifact_blob_generations g
    WHERE g.digest=NEW.digest AND g.state='published'
 )
 OR EXISTS (
    SELECT 1 FROM module_artifact_blob_gc_candidates c
    WHERE c.digest=NEW.digest AND c.state='deleting'
 )
BEGIN SELECT RAISE(ABORT,'legacy CAS copy evidence is permanent'); END;
CREATE TRIGGER module_blob_cutover_copy_delete_guard
BEFORE DELETE ON module_artifact_blob_cutover_copies
BEGIN SELECT RAISE(ABORT,'legacy CAS copy evidence is permanent'); END;
CREATE TRIGGER module_blob_cutover_copy_nonserving_guard
BEFORE UPDATE ON module_artifact_blob_generations
WHEN NEW.state='published' AND EXISTS (
    SELECT 1 FROM module_artifact_blob_cutover_copies c
    WHERE c.generation_id=NEW.generation_id
)
BEGIN SELECT RAISE(ABORT,'legacy CAS copy requires coordinated storage cutover before publication'); END;
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = SupportedBackend::new(manager.get_database_backend())?;
        if backend == SupportedBackend::Postgres {
            db.execute_unprepared(
                "LOCK TABLE module_artifact_blob_generations,
                            module_artifact_blob_gc_candidates
                 IN SHARE ROW EXCLUSIVE MODE NOWAIT",
            )
            .await?;
        }
        db.execute_unprepared(match backend {
            SupportedBackend::Postgres => POSTGRES,
            SupportedBackend::Sqlite => SQLITE,
        })
        .await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "legacy CAS copy authority cannot be removed safely".into(),
        ))
    }
}
