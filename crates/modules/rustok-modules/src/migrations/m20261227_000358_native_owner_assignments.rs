//! Current deployment-owned native worker peers and exact release assignments.
//! Nothing is auto-granted from existing candidate or publication records.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const TABLES: &str = r#"
CREATE TABLE module_native_owner_peers (
    worker_id TEXT PRIMARY KEY NOT NULL,
    fingerprint TEXT NOT NULL UNIQUE,
    enabled INTEGER NOT NULL CHECK (enabled IN (0,1)),
    CHECK (length(fingerprint)=71 AND substr(fingerprint,1,7)='sha256:')
);
CREATE TABLE module_native_owner_assignments (
    build_id TEXT PRIMARY KEY NOT NULL REFERENCES module_native_candidate_build_inputs(build_id),
    worker_id TEXT NOT NULL REFERENCES module_native_owner_peers(worker_id),
    lease_request_id TEXT NOT NULL UNIQUE,
    publication_id TEXT NOT NULL UNIQUE,
    release_request_id TEXT NOT NULL UNIQUE,
    expires_at_ms BIGINT NOT NULL CHECK (expires_at_ms > 0),
    identity_json TEXT NOT NULL,
    grant_mask INTEGER NOT NULL CHECK (grant_mask BETWEEN 0 AND 31)
);
CREATE INDEX module_native_owner_assignments_worker ON module_native_owner_assignments(worker_id);
"#;

const POSTGRES: &str = r#"
CREATE FUNCTION module_native_owner_peer_guard() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP <> 'UPDATE' OR NEW.worker_id IS DISTINCT FROM OLD.worker_id THEN
        RAISE EXCEPTION 'native owner worker identity is immutable' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_native_owner_peer_guard BEFORE UPDATE OR DELETE ON module_native_owner_peers
FOR EACH ROW EXECUTE FUNCTION module_native_owner_peer_guard();
CREATE TRIGGER module_native_owner_peer_no_truncate BEFORE TRUNCATE ON module_native_owner_peers
FOR EACH STATEMENT EXECUTE FUNCTION module_native_owner_peer_guard();
CREATE FUNCTION module_native_owner_assignment_guard() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP <> 'UPDATE' OR NEW.build_id IS DISTINCT FROM OLD.build_id
       OR NEW.worker_id IS DISTINCT FROM OLD.worker_id
       OR NEW.lease_request_id IS DISTINCT FROM OLD.lease_request_id
       OR NEW.publication_id IS DISTINCT FROM OLD.publication_id
       OR NEW.release_request_id IS DISTINCT FROM OLD.release_request_id
       OR NEW.expires_at_ms IS DISTINCT FROM OLD.expires_at_ms
       OR NEW.identity_json IS DISTINCT FROM OLD.identity_json THEN
        RAISE EXCEPTION 'native owner assignment identity is immutable' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_native_owner_assignment_guard BEFORE UPDATE OR DELETE ON module_native_owner_assignments
FOR EACH ROW EXECUTE FUNCTION module_native_owner_assignment_guard();
CREATE TRIGGER module_native_owner_assignment_no_truncate BEFORE TRUNCATE ON module_native_owner_assignments
FOR EACH STATEMENT EXECUTE FUNCTION module_native_owner_assignment_guard();
"#;

const SQLITE: &str = r#"
CREATE TRIGGER module_native_owner_peer_insert_guard BEFORE INSERT ON module_native_owner_peers
WHEN EXISTS (SELECT 1 FROM module_native_owner_peers p
 WHERE p.rowid=NEW.rowid OR p.worker_id=NEW.worker_id OR p.fingerprint=NEW.fingerprint)
BEGIN SELECT RAISE(ABORT,'native owner peer identity already exists'); END;
CREATE TRIGGER module_native_owner_peer_update_guard BEFORE UPDATE ON module_native_owner_peers
WHEN NEW.rowid IS NOT OLD.rowid OR NEW.worker_id IS NOT OLD.worker_id OR EXISTS (
 SELECT 1 FROM module_native_owner_peers p WHERE p.worker_id<>OLD.worker_id AND p.fingerprint=NEW.fingerprint)
BEGIN SELECT RAISE(ABORT,'native owner worker identity is immutable or fingerprint is assigned'); END;
CREATE TRIGGER module_native_owner_peer_no_delete BEFORE DELETE ON module_native_owner_peers
BEGIN SELECT RAISE(ABORT,'native owner worker identity is immutable'); END;
CREATE TRIGGER module_native_owner_assignment_insert_guard BEFORE INSERT ON module_native_owner_assignments
WHEN EXISTS (SELECT 1 FROM module_native_owner_assignments a
 WHERE a.rowid=NEW.rowid OR a.build_id=NEW.build_id OR a.lease_request_id=NEW.lease_request_id
    OR a.publication_id=NEW.publication_id OR a.release_request_id=NEW.release_request_id)
BEGIN SELECT RAISE(ABORT,'native owner assignment identity already exists'); END;
CREATE TRIGGER module_native_owner_assignment_update_guard BEFORE UPDATE ON module_native_owner_assignments
WHEN NEW.rowid IS NOT OLD.rowid OR NEW.build_id IS NOT OLD.build_id OR NEW.worker_id IS NOT OLD.worker_id
 OR NEW.lease_request_id IS NOT OLD.lease_request_id OR NEW.publication_id IS NOT OLD.publication_id
 OR NEW.release_request_id IS NOT OLD.release_request_id OR NEW.expires_at_ms IS NOT OLD.expires_at_ms
 OR NEW.identity_json IS NOT OLD.identity_json
BEGIN SELECT RAISE(ABORT,'native owner assignment identity is immutable'); END;
CREATE TRIGGER module_native_owner_assignment_no_delete BEFORE DELETE ON module_native_owner_assignments
BEGIN SELECT RAISE(ABORT,'native owner assignment identity is immutable'); END;
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let guards = match SupportedBackend::new(manager.get_database_backend())? {
            SupportedBackend::Postgres => POSTGRES,
            SupportedBackend::Sqlite => SQLITE,
        };
        manager
            .get_connection()
            .execute_unprepared(&format!("{TABLES}{guards}"))
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = SupportedBackend::new(manager.get_database_backend())?;
        if backend == SupportedBackend::Postgres {
            db.execute_unprepared("LOCK TABLE module_native_owner_peers, module_native_owner_assignments IN ACCESS EXCLUSIVE MODE").await?;
        }
        if db
            .query_one_raw(sea_orm::Statement::from_string(
                manager.get_database_backend(),
                "SELECT 1 FROM module_native_owner_peers UNION ALL SELECT 1 FROM module_native_owner_assignments LIMIT 1",
            ))
            .await?
            .is_some()
        {
            return Err(DbErr::Migration(
                "native owner bindings require forward migration".into(),
            ));
        }
        db.execute_unprepared(
            "DROP TABLE module_native_owner_assignments; DROP TABLE module_native_owner_peers",
        )
        .await?;
        if backend == SupportedBackend::Postgres {
            db.execute_unprepared("DROP FUNCTION module_native_owner_assignment_guard(); DROP FUNCTION module_native_owner_peer_guard()").await?;
        }
        Ok(())
    }
}
