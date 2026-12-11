//! Bind new GC candidates to immutable physical CAS generations.
//! Legacy candidates remain unbound and may not acquire retirement authority.
use sea_orm::{ConnectionTrait, Statement};
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
ALTER TABLE module_artifact_blob_gc_candidates ADD COLUMN generation_id UUID
    REFERENCES module_artifact_blob_generations(generation_id);
CREATE INDEX module_blob_gc_generation_candidate_idx
    ON module_artifact_blob_gc_candidates(generation_id) WHERE generation_id IS NOT NULL;
CREATE FUNCTION module_blob_gc_generation_candidate_guard()
RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
    IF TG_OP='INSERT' THEN
        IF NEW.generation_id IS NULL OR (NEW.state='marked' AND EXISTS (
            SELECT 1 FROM module_artifact_blob_generations g
            WHERE g.generation_id=NEW.generation_id AND g.digest=NEW.digest AND g.state='published'
        )) THEN RETURN NEW; END IF;
    ELSIF TG_OP='UPDATE' THEN
        IF NEW.digest=OLD.digest AND NEW.generation_id IS NOT DISTINCT FROM OLD.generation_id
           AND (OLD.generation_id IS NULL OR (
               OLD.state='marked' AND NEW.state='deleting'
               AND NEW.first_seen_unreferenced_at=OLD.first_seen_unreferenced_at
               AND NEW.grace_ends_at=OLD.grace_ends_at AND NEW.created_at=OLD.created_at
               AND NEW.revision-1=OLD.revision AND NEW.delete_started_at>=OLD.grace_ends_at
               AND EXISTS (SELECT 1 FROM module_artifact_blob_generations g
                   WHERE g.generation_id=NEW.generation_id AND g.digest=NEW.digest AND g.state='published')
           )) THEN RETURN NEW; END IF;
    ELSIF TG_OP='DELETE' THEN
        IF OLD.generation_id IS NULL OR OLD.state='marked' OR EXISTS (
            SELECT 1 FROM module_artifact_blob_generations g
            WHERE g.generation_id=OLD.generation_id AND g.digest=OLD.digest
              AND g.state='retired' AND g.retired_claim_revision=OLD.revision
        ) THEN RETURN OLD; END IF;
    END IF;
    RAISE EXCEPTION 'CAS GC physical claim binding is invalid' USING ERRCODE='23514';
END $$;
CREATE TRIGGER module_blob_gc_generation_candidate_guard
BEFORE INSERT OR UPDATE OR DELETE ON module_artifact_blob_gc_candidates
FOR EACH ROW EXECUTE FUNCTION module_blob_gc_generation_candidate_guard();
CREATE TRIGGER module_blob_gc_generation_candidate_truncate_guard
BEFORE TRUNCATE ON module_artifact_blob_gc_candidates
FOR EACH STATEMENT EXECUTE FUNCTION module_blob_gc_generation_candidate_guard();
CREATE FUNCTION module_blob_gc_generation_retirement_guard()
RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
    IF (NEW.state='retired' AND NOT EXISTS (
        SELECT 1 FROM module_artifact_blob_gc_candidates c
        WHERE c.digest=NEW.digest AND c.generation_id=NEW.generation_id
          AND c.state='deleting' AND c.revision=NEW.retired_claim_revision
    )) OR (NEW.state='published' AND EXISTS (
        SELECT 1 FROM module_artifact_blob_gc_candidates c
        WHERE c.digest=NEW.digest AND c.state='deleting'
    )) THEN
        RAISE EXCEPTION 'CAS generation conflicts with GC claim authority' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_blob_gc_generation_retirement_guard
BEFORE UPDATE ON module_artifact_blob_generations
FOR EACH ROW EXECUTE FUNCTION module_blob_gc_generation_retirement_guard();
"#;

const SQLITE: &str = r#"
ALTER TABLE module_artifact_blob_gc_candidates ADD COLUMN generation_id TEXT
    REFERENCES module_artifact_blob_generations(generation_id);
CREATE INDEX module_blob_gc_generation_candidate_idx
    ON module_artifact_blob_gc_candidates(generation_id) WHERE generation_id IS NOT NULL;
CREATE TRIGGER module_blob_gc_generation_candidate_insert
BEFORE INSERT ON module_artifact_blob_gc_candidates
WHEN EXISTS (SELECT 1 FROM module_artifact_blob_gc_candidates c
             WHERE c.digest=NEW.digest AND c.generation_id IS NOT NULL)
 OR (NEW.generation_id IS NOT NULL AND (NEW.state<>'marked' OR NOT EXISTS (
     SELECT 1 FROM module_artifact_blob_generations g
     WHERE g.generation_id=NEW.generation_id AND g.digest=NEW.digest AND g.state='published'
 )))
BEGIN SELECT RAISE(ABORT,'CAS GC physical claim binding is invalid'); END;
CREATE TRIGGER module_blob_gc_generation_candidate_update
BEFORE UPDATE ON module_artifact_blob_gc_candidates
WHEN NEW.digest IS NOT OLD.digest OR NEW.generation_id IS NOT OLD.generation_id
 OR (OLD.generation_id IS NOT NULL AND NOT (
     OLD.state='marked' AND NEW.state='deleting'
     AND NEW.first_seen_unreferenced_at=OLD.first_seen_unreferenced_at
     AND NEW.grace_ends_at=OLD.grace_ends_at AND NEW.created_at=OLD.created_at
     AND NEW.revision-1=OLD.revision AND NEW.delete_started_at>=OLD.grace_ends_at
     AND EXISTS (SELECT 1 FROM module_artifact_blob_generations g
         WHERE g.generation_id=NEW.generation_id AND g.digest=NEW.digest AND g.state='published')
 ))
BEGIN SELECT RAISE(ABORT,'CAS GC physical claim binding is invalid'); END;
CREATE TRIGGER module_blob_gc_generation_candidate_delete
BEFORE DELETE ON module_artifact_blob_gc_candidates
WHEN OLD.generation_id IS NOT NULL AND OLD.state='deleting' AND NOT EXISTS (
    SELECT 1 FROM module_artifact_blob_generations g
    WHERE g.generation_id=OLD.generation_id AND g.digest=OLD.digest
      AND g.state='retired' AND g.retired_claim_revision=OLD.revision
)
BEGIN SELECT RAISE(ABORT,'CAS GC physical claim binding is invalid'); END;
CREATE TRIGGER module_blob_gc_generation_retirement_guard
BEFORE UPDATE ON module_artifact_blob_generations
WHEN (NEW.state='retired' AND NOT EXISTS (
    SELECT 1 FROM module_artifact_blob_gc_candidates c
    WHERE c.digest=NEW.digest AND c.generation_id=NEW.generation_id
      AND c.state='deleting' AND c.revision=NEW.retired_claim_revision
)) OR (NEW.state='published' AND EXISTS (
    SELECT 1 FROM module_artifact_blob_gc_candidates c
    WHERE c.digest=NEW.digest AND c.state='deleting'
))
BEGIN SELECT RAISE(ABORT,'CAS generation conflicts with GC claim authority'); END;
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
                "LOCK TABLE module_artifact_blob_gc_candidates, module_artifact_blob_generations
                 IN SHARE ROW EXCLUSIVE MODE NOWAIT",
            )
            .await?;
        }
        // Never infer a generation binding for an old deleting candidate.
        if db
            .query_one_raw(Statement::from_string(
                backend.db_backend(),
                "SELECT 1 FROM module_artifact_blob_gc_candidates c
             JOIN module_artifact_blob_generations g ON g.digest=c.digest
             WHERE c.state='deleting' AND (g.state='published'
                  OR (g.state='retired' AND g.retired_claim_revision=c.revision))
             LIMIT 1",
            ))
            .await?
            .is_some()
        {
            return Err(DbErr::Migration(
                "ambiguous legacy CAS generation claim; offline reconciliation required".into(),
            ));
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
            "CAS GC generation claim authority cannot be removed safely".into(),
        ))
    }
}
