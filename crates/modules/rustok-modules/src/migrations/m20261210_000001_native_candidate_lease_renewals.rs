use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

const TABLE: &str = r#"
CREATE TABLE module_native_candidate_lease_renewals (
    lease_id TEXT NOT NULL REFERENCES module_native_candidate_build_leases(lease_id) ON DELETE RESTRICT,
    previous_expires_at_ms BIGINT NOT NULL,
    renewed_at_ms BIGINT NOT NULL CHECK (renewed_at_ms > 0),
    expires_at_ms BIGINT NOT NULL CHECK (expires_at_ms - renewed_at_ms = 900000),
    PRIMARY KEY (lease_id, previous_expires_at_ms),
    CHECK (renewed_at_ms < previous_expires_at_ms AND previous_expires_at_ms < expires_at_ms)
);
"#;

const POSTGRES: &str = r#"
CREATE FUNCTION module_native_candidate_renewal_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
    base_revision BIGINT;
    base_hash TEXT;
    candidate JSONB;
    lease module_native_candidate_build_leases%ROWTYPE;
    now_ms BIGINT;
    prior_expiry BIGINT;
BEGIN
    IF TG_OP <> 'INSERT' THEN
        RAISE EXCEPTION 'native candidate renewal history is immutable' USING ERRCODE='23514';
    END IF;
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'native candidate renewal requires READ COMMITTED' USING ERRCODE='23514';
    END IF;
    SELECT * INTO STRICT lease FROM module_native_candidate_build_leases WHERE lease_id = NEW.lease_id;
    SELECT revision, manifest_hash INTO base_revision, base_hash
      FROM platform_state WHERE id = 'active' FOR SHARE NOWAIT;
    SELECT input_json::jsonb INTO candidate FROM module_native_candidate_build_inputs
      WHERE build_id = lease.build_id FOR UPDATE NOWAIT;
    now_ms := floor(extract(epoch FROM clock_timestamp()) * 1000);
    SELECT COALESCE(MAX(r.expires_at_ms), lease.expires_at_ms) INTO prior_expiry
      FROM module_native_candidate_lease_renewals r WHERE r.lease_id = NEW.lease_id;
    IF base_revision IS NULL OR candidate IS NULL
       OR (candidate #>> '{binding,candidate,base_revision}') IS DISTINCT FROM base_revision::TEXT
       OR (candidate #>> '{binding,candidate,base_manifest_hash}') IS DISTINCT FROM base_hash
       OR now_ms < lease.issued_at_ms OR now_ms >= prior_expiry
       OR NEW.renewed_at_ms > now_ms OR NEW.previous_expires_at_ms <> prior_expiry
       OR EXISTS (SELECT 1 FROM module_native_candidate_build_leases l
                  WHERE l.build_id = lease.build_id AND l.expires_at_ms > lease.expires_at_ms) THEN
        RAISE EXCEPTION 'native candidate renewal requires the latest live lease and current base' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_native_candidate_renewal_guard
BEFORE INSERT OR UPDATE OR DELETE ON module_native_candidate_lease_renewals
FOR EACH ROW EXECUTE FUNCTION module_native_candidate_renewal_guard();
CREATE TRIGGER module_native_candidate_renewal_no_truncate
BEFORE TRUNCATE ON module_native_candidate_lease_renewals
FOR EACH STATEMENT EXECUTE FUNCTION module_native_candidate_renewal_guard();

-- The original guard acquires the common serving and intake fences.
CREATE FUNCTION module_native_candidate_extended_lease_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM module_native_candidate_build_leases l
          JOIN module_native_candidate_lease_renewals r ON r.lease_id = l.lease_id
          WHERE l.build_id = NEW.build_id AND r.expires_at_ms > NEW.issued_at_ms
    ) THEN
        RAISE EXCEPTION 'native candidate lease overlaps a renewed lease' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_native_candidate_lease_guard_renewals
BEFORE INSERT ON module_native_candidate_build_leases
FOR EACH ROW EXECUTE FUNCTION module_native_candidate_extended_lease_guard();
"#;

const SQLITE: &str = r#"
CREATE TRIGGER module_native_candidate_renewal_insert_guard
BEFORE INSERT ON module_native_candidate_lease_renewals
WHEN typeof(NEW.renewed_at_ms) <> 'integer' OR typeof(NEW.expires_at_ms) <> 'integer'
  OR typeof(NEW.previous_expires_at_ms) <> 'integer'
  OR EXISTS (SELECT 1 FROM module_native_candidate_lease_renewals r WHERE r.rowid = NEW.rowid)
  OR NOT EXISTS (
    SELECT 1 FROM module_native_candidate_build_leases l
      JOIN module_native_candidate_build_inputs i ON i.build_id = l.build_id
      JOIN platform_state p ON p.id = 'active'
      CROSS JOIN (SELECT CAST(ROUND((julianday('now') - 2440587.5) * 86400000) AS INTEGER) AS now_ms) clock
      WHERE l.lease_id = NEW.lease_id
        AND p.revision = json_extract(i.input_json, '$.binding.candidate.base_revision')
        AND p.manifest_hash = json_extract(i.input_json, '$.binding.candidate.base_manifest_hash')
        AND clock.now_ms >= l.issued_at_ms AND clock.now_ms < NEW.previous_expires_at_ms
        AND NEW.renewed_at_ms <= clock.now_ms
        AND NEW.previous_expires_at_ms = COALESCE(
          (SELECT MAX(r.expires_at_ms) FROM module_native_candidate_lease_renewals r
            WHERE r.lease_id = NEW.lease_id), l.expires_at_ms)
        AND NOT EXISTS (SELECT 1 FROM module_native_candidate_build_leases n
          WHERE n.build_id = l.build_id AND n.expires_at_ms > l.expires_at_ms)
  )
BEGIN SELECT RAISE(ABORT, 'native candidate renewal requires the latest live lease and current base'); END;
CREATE TRIGGER module_native_candidate_renewal_no_update
BEFORE UPDATE ON module_native_candidate_lease_renewals
BEGIN SELECT RAISE(ABORT, 'native candidate renewal history is immutable'); END;
CREATE TRIGGER module_native_candidate_renewal_no_delete
BEFORE DELETE ON module_native_candidate_lease_renewals
BEGIN SELECT RAISE(ABORT, 'native candidate renewal history is immutable'); END;
CREATE TRIGGER module_native_candidate_lease_guard_renewals
BEFORE INSERT ON module_native_candidate_build_leases
WHEN EXISTS (
    SELECT 1 FROM module_native_candidate_build_leases l
      JOIN module_native_candidate_lease_renewals r ON r.lease_id = l.lease_id
      WHERE l.build_id = NEW.build_id AND r.expires_at_ms > NEW.issued_at_ms
)
BEGIN SELECT RAISE(ABORT, 'native candidate lease overlaps a renewed lease'); END;
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let backend =
            SupportedBackend::new(manager.get_database_backend()).map_err(sea_orm::DbErr::from)?;
        let guards = match backend {
            SupportedBackend::Postgres => POSTGRES,
            SupportedBackend::Sqlite => SQLITE,
        };
        manager
            .get_connection()
            .execute_unprepared(&format!("{TABLE}{guards}"))
            .await?;
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "native candidate renewal history cannot be removed by a down migration".into(),
        ))
    }
}
