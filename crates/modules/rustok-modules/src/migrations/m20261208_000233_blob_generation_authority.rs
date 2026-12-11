//! Permanent CAS generation identities and immutable digest revision authority.
//! Schema-only generation preparation: existing digest-path storage is not
//! switched or backfilled until the coordinated, verified storage cutover.
use sea_orm::{ConnectionTrait, Statement};
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE FUNCTION module_artifact_blob_gc_revision_guard()
RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
    IF TG_OP='INSERT' THEN
        IF NEW.last_revision=0 THEN RETURN NEW; END IF;
    ELSIF TG_OP='UPDATE' THEN
        IF NEW.digest=OLD.digest AND
           (NEW.last_revision=OLD.last_revision OR
            (OLD.last_revision<9223372036854775807 AND
             NEW.last_revision-1=OLD.last_revision)) THEN
            RETURN NEW;
        END IF;
    END IF;
    RAISE EXCEPTION 'CAS digest revision authority is permanent' USING ERRCODE='23514';
END $$;
CREATE TRIGGER module_artifact_blob_gc_revision_guard
BEFORE INSERT OR UPDATE OR DELETE ON module_artifact_blob_gc_revisions
FOR EACH ROW EXECUTE FUNCTION module_artifact_blob_gc_revision_guard();
CREATE TRIGGER module_artifact_blob_gc_revision_truncate_guard
BEFORE TRUNCATE ON module_artifact_blob_gc_revisions
FOR EACH STATEMENT EXECUTE FUNCTION module_artifact_blob_gc_revision_guard();

CREATE TABLE module_artifact_blob_generations (
    generation_id UUID PRIMARY KEY CHECK (generation_id<>'00000000-0000-0000-0000-000000000000'),
    digest TEXT NOT NULL REFERENCES module_artifact_blob_gc_revisions(digest),
    storage_key TEXT NOT NULL UNIQUE CHECK (length(storage_key)>0),
    state TEXT NOT NULL CHECK (state IN ('reserved','published','retired')),
    retired_claim_revision BIGINT NULL CHECK (retired_claim_revision>0),
    CHECK (digest ~ '^sha256:[0-9a-f]{64}$'),
    CHECK ((state='retired')=(retired_claim_revision IS NOT NULL)),
    UNIQUE (digest, retired_claim_revision)
);
CREATE UNIQUE INDEX module_artifact_blob_generation_active
ON module_artifact_blob_generations(digest) WHERE state='published';
CREATE FUNCTION module_artifact_blob_generation_guard()
RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
    IF TG_OP='INSERT' THEN
        IF NEW.state='reserved' THEN RETURN NEW; END IF;
    ELSIF TG_OP='UPDATE' THEN
        IF ROW(NEW.generation_id,NEW.digest,NEW.storage_key)
           IS NOT DISTINCT FROM ROW(OLD.generation_id,OLD.digest,OLD.storage_key)
           AND ((OLD.state='reserved' AND NEW.state='published')
             OR (OLD.state='published' AND NEW.state='retired' AND EXISTS (
                 SELECT 1 FROM module_artifact_blob_gc_candidates candidate
                 JOIN module_artifact_blob_gc_revisions authority
                   ON authority.digest=candidate.digest
                 WHERE candidate.digest=NEW.digest AND candidate.state='deleting'
                   AND candidate.revision=NEW.retired_claim_revision
                   AND authority.last_revision=candidate.revision))) THEN
            RETURN NEW;
        END IF;
    END IF;
    RAISE EXCEPTION 'CAS physical generation is permanent' USING ERRCODE='23514';
END $$;
CREATE TRIGGER module_artifact_blob_generation_guard
BEFORE INSERT OR UPDATE OR DELETE ON module_artifact_blob_generations
FOR EACH ROW EXECUTE FUNCTION module_artifact_blob_generation_guard();
CREATE TRIGGER module_artifact_blob_generation_truncate_guard
BEFORE TRUNCATE ON module_artifact_blob_generations
FOR EACH STATEMENT EXECUTE FUNCTION module_artifact_blob_generation_guard();
"#;

const SQLITE: &str = r#"
CREATE TRIGGER module_artifact_blob_gc_revision_insert_guard
BEFORE INSERT ON module_artifact_blob_gc_revisions
WHEN NEW.last_revision<>0 OR EXISTS (
    SELECT 1 FROM module_artifact_blob_gc_revisions WHERE digest=NEW.digest)
BEGIN SELECT RAISE(ABORT,'CAS digest revision authority is permanent'); END;
CREATE TRIGGER module_artifact_blob_gc_revision_update_guard
BEFORE UPDATE ON module_artifact_blob_gc_revisions
WHEN NEW.digest IS NOT OLD.digest OR NOT (
    NEW.last_revision=OLD.last_revision OR
    (OLD.last_revision<9223372036854775807 AND NEW.last_revision-1=OLD.last_revision))
BEGIN SELECT RAISE(ABORT,'CAS digest revision authority is permanent'); END;
CREATE TRIGGER module_artifact_blob_gc_revision_delete_guard
BEFORE DELETE ON module_artifact_blob_gc_revisions
BEGIN SELECT RAISE(ABORT,'CAS digest revision authority is permanent'); END;

CREATE TABLE module_artifact_blob_generations (
    generation_id TEXT PRIMARY KEY NOT NULL CHECK (
        length(generation_id)=36 AND generation_id<>'00000000-0000-0000-0000-000000000000'
        AND substr(generation_id,9,1)='-' AND substr(generation_id,14,1)='-'
        AND substr(generation_id,19,1)='-' AND substr(generation_id,24,1)='-'
        AND length(replace(generation_id,'-',''))=32
        AND replace(generation_id,'-','') NOT GLOB '*[^0-9a-f]*'),
    digest TEXT NOT NULL REFERENCES module_artifact_blob_gc_revisions(digest),
    storage_key TEXT NOT NULL UNIQUE CHECK (length(storage_key)>0),
    state TEXT NOT NULL CHECK (state IN ('reserved','published','retired')),
    retired_claim_revision INTEGER NULL CHECK (
        retired_claim_revision IS NULL OR
        (typeof(retired_claim_revision)='integer' AND retired_claim_revision>0)),
    CHECK (length(digest)=71 AND substr(digest,1,7)='sha256:'
           AND substr(digest,8) NOT GLOB '*[^0-9a-f]*'),
    CHECK ((state='retired')=(retired_claim_revision IS NOT NULL)),
    UNIQUE (digest, retired_claim_revision)
);
CREATE UNIQUE INDEX module_artifact_blob_generation_active
ON module_artifact_blob_generations(digest) WHERE state='published';
CREATE TRIGGER module_artifact_blob_generation_insert_guard
BEFORE INSERT ON module_artifact_blob_generations
WHEN NEW.state<>'reserved' OR EXISTS (
    SELECT 1 FROM module_artifact_blob_generations
     WHERE generation_id=NEW.generation_id OR storage_key=NEW.storage_key)
BEGIN SELECT RAISE(ABORT,'CAS physical generation is permanent'); END;
CREATE TRIGGER module_artifact_blob_generation_update_guard
BEFORE UPDATE ON module_artifact_blob_generations
WHEN NEW.generation_id IS NOT OLD.generation_id OR NEW.digest IS NOT OLD.digest
  OR NEW.storage_key IS NOT OLD.storage_key
  OR NOT ((OLD.state='reserved' AND NEW.state='published')
       OR (OLD.state='published' AND NEW.state='retired' AND EXISTS (
           SELECT 1 FROM module_artifact_blob_gc_candidates candidate
           JOIN module_artifact_blob_gc_revisions authority ON authority.digest=candidate.digest
           WHERE candidate.digest=NEW.digest AND candidate.state='deleting'
             AND candidate.revision=NEW.retired_claim_revision
             AND authority.last_revision=candidate.revision)))
  OR (NEW.state='published' AND EXISTS (
      SELECT 1 FROM module_artifact_blob_generations
       WHERE digest=NEW.digest AND state='published' AND generation_id<>NEW.generation_id))
  OR (NEW.retired_claim_revision IS NOT NULL AND EXISTS (
      SELECT 1 FROM module_artifact_blob_generations
       WHERE digest=NEW.digest AND retired_claim_revision=NEW.retired_claim_revision
         AND generation_id<>NEW.generation_id))
BEGIN SELECT RAISE(ABORT,'CAS physical generation is permanent'); END;
CREATE TRIGGER module_artifact_blob_generation_delete_guard
BEFORE DELETE ON module_artifact_blob_generations
BEGIN SELECT RAISE(ABORT,'CAS physical generation is permanent'); END;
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
                "LOCK TABLE module_artifact_blob_gc_revisions,
                            module_artifact_blob_gc_candidates
                 IN SHARE ROW EXCLUSIVE MODE NOWAIT",
            )
            .await?;
        }
        let invalid = db
            .query_one_raw(Statement::from_string(
                backend.db_backend(),
                "SELECT 1 FROM module_artifact_blob_gc_candidates candidate
             LEFT JOIN module_artifact_blob_gc_revisions authority
               ON authority.digest=candidate.digest
             WHERE authority.digest IS NULL OR authority.last_revision<>candidate.revision
             LIMIT 1",
            ))
            .await?;
        if invalid.is_some() {
            return Err(DbErr::Migration(
                "CAS candidate revision differs from durable authority; offline reconciliation required".into(),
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
            "CAS physical generation authority cannot be removed safely".into(),
        ))
    }
}
