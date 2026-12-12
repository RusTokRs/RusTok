//! Distributed owner admission for exact physical AWS S3 version effects.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const SCOPE: &str = "a.tenant_id=NEW.tenant_id AND a.data_owner_id=NEW.data_owner_id
    AND a.namespace_instance_id=NEW.namespace_instance_id AND a.restore_id=NEW.restore_id";
const ACTIVE: &str = "EXISTS (SELECT 1 FROM module_artifact_data_restore_cleanup_authorizations a
    JOIN module_artifact_data_restore_cleanup_absences x ON x.tenant_id=a.tenant_id
      AND x.data_owner_id=a.data_owner_id AND x.namespace_instance_id=a.namespace_instance_id
      AND x.restore_id=a.restore_id AND x.cancel_id=a.cancel_id AND x.evidence_id=a.evidence_id
      AND x.inventory_digest=a.inventory_digest AND x.object_count=a.reserved_objects
    JOIN module_artifact_data_snapshot_holds h ON h.tenant_id=a.tenant_id AND h.snapshot_id=a.snapshot_id
      AND h.data_owner_id=a.data_owner_id AND h.namespace_instance_id=a.namespace_instance_id
      AND h.holder_kind='restore' AND h.holder_id=a.restore_id AND h.drain_cancel_id=a.cancel_id
      AND h.released_at IS NULL
    JOIN module_artifact_data_physical_keys k ON k.tenant_id=a.tenant_id AND k.data_owner_id=a.data_owner_id
      AND k.namespace_instance_id=a.namespace_instance_id AND k.storage_key=NEW.storage_key
      AND k.abandoned_at IS NOT NULL AND k.state='reserved' AND k.retired_at IS NULL
    WHERE a.tenant_id=NEW.tenant_id AND a.data_owner_id=NEW.data_owner_id
      AND a.namespace_instance_id=NEW.namespace_instance_id AND a.restore_id=NEW.restore_id)";
const SAME: &str = "NEW.attempt_id=OLD.attempt_id AND NEW.tenant_id=OLD.tenant_id
    AND NEW.data_owner_id=OLD.data_owner_id AND NEW.namespace_instance_id=OLD.namespace_instance_id
    AND NEW.restore_id=OLD.restore_id AND NEW.executor_id=OLD.executor_id
    AND NEW.bucket_owner=OLD.bucket_owner AND NEW.bucket=OLD.bucket AND NEW.region=OLD.region
    AND NEW.storage_key=OLD.storage_key AND NEW.version_id=OLD.version_id
    AND NEW.delete_marker=OLD.delete_marker AND NEW.plan_digest=OLD.plan_digest
    AND NEW.fence_digest=OLD.fence_digest AND NEW.deployment_digest=OLD.deployment_digest
    AND NEW.started_at=OLD.started_at";
const PENDING: &str = "EXISTS (SELECT 1 FROM module_artifact_data_restore_version_attempts e
    WHERE e.tenant_id=NEW.tenant_id AND e.data_owner_id=NEW.data_owner_id
      AND e.namespace_instance_id=NEW.namespace_instance_id AND e.restore_id=NEW.restore_id
      AND e.settled_at IS NULL)";
const DUP: &str = "EXISTS (SELECT 1 FROM module_artifact_data_restore_version_attempts e
    WHERE e.attempt_id=NEW.attempt_id OR (e.bucket_owner=NEW.bucket_owner AND e.bucket=NEW.bucket
      AND e.storage_key=NEW.storage_key AND e.version_id=NEW.version_id))";
const DISTINCT_EVIDENCE: &str =
    "NOT EXISTS (SELECT 1 FROM module_artifact_data_restore_cleanup_authorizations a
    WHERE a.tenant_id=NEW.tenant_id AND (a.evidence_id=NEW.settlement_evidence_id
      OR a.evidence_digest=NEW.settlement_evidence_digest))";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = SupportedBackend::new(manager.get_database_backend())?;
        let (id, time, collation, bytes, suffix) = match backend {
            SupportedBackend::Postgres => (
                "UUID",
                "TIMESTAMPTZ",
                " COLLATE \"C\"",
                "octet_length(version_id)",
                "",
            ),
            SupportedBackend::Sqlite => (
                "TEXT",
                "TEXT",
                " COLLATE BINARY",
                "length(CAST(version_id AS BLOB))",
                " WITHOUT ROWID",
            ),
        };
        if backend == SupportedBackend::Postgres {
            db.execute_unprepared("LOCK TABLE module_artifact_data_restore_cancellations IN ACCESS EXCLUSIVE MODE NOWAIT").await?;
        }
        db.execute_unprepared(&format!(
            "CREATE TABLE module_artifact_data_restore_version_attempts (
                attempt_id {id} PRIMARY KEY NOT NULL, tenant_id {id} NOT NULL, data_owner_id {id} NOT NULL,
                namespace_instance_id {id} NOT NULL, restore_id {id} NOT NULL, executor_id {id} NOT NULL,
                bucket_owner TEXT{collation} NOT NULL CHECK(length(bucket_owner)=12),
                bucket TEXT{collation} NOT NULL CHECK(length(bucket) BETWEEN 3 AND 63),
                region TEXT NOT NULL CHECK(length(region) BETWEEN 1 AND 64),
                storage_key TEXT{collation} NOT NULL CHECK(length(storage_key) BETWEEN 1 AND 256),
                version_id TEXT{collation} NOT NULL CHECK({bytes} BETWEEN 1 AND 2048 AND version_id<>'null'),
                delete_marker BOOLEAN NOT NULL CHECK(delete_marker IN (TRUE,FALSE)),
                plan_digest TEXT NOT NULL CHECK(length(plan_digest)=71),
                fence_digest TEXT NOT NULL CHECK(length(fence_digest)=71),
                deployment_digest TEXT NOT NULL CHECK(length(deployment_digest)=71),
                started_at {time} NOT NULL, settled_at {time} NULL,
                settlement_evidence_id {id} NULL UNIQUE, settlement_evidence_digest TEXT NULL UNIQUE,
                settlement_attestor_id {id} NULL,
                CHECK ((settled_at IS NULL AND settlement_evidence_id IS NULL AND settlement_evidence_digest IS NULL
                    AND settlement_attestor_id IS NULL) OR (settled_at IS NOT NULL AND settlement_evidence_id IS NOT NULL
                    AND settlement_evidence_digest IS NOT NULL AND length(settlement_evidence_digest)=71
                    AND settlement_attestor_id IS NOT NULL AND settlement_attestor_id<>executor_id
                    AND settlement_evidence_digest NOT IN (plan_digest,fence_digest,deployment_digest))),
                UNIQUE(bucket_owner,bucket,storage_key,version_id),
                FOREIGN KEY(tenant_id,data_owner_id,namespace_instance_id,restore_id)
                    REFERENCES module_artifact_data_restore_cleanup_authorizations(tenant_id,data_owner_id,namespace_instance_id,restore_id)
            ){suffix};
            CREATE UNIQUE INDEX idx_restore_version_pending ON module_artifact_data_restore_version_attempts
                (tenant_id,data_owner_id,namespace_instance_id,restore_id) WHERE settled_at IS NULL"
        )).await?;
        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(&format!(
                    "ALTER TABLE module_artifact_data_restore_version_attempts ENABLE ROW LEVEL SECURITY;
                     CREATE POLICY module_restore_version_scope ON module_artifact_data_restore_version_attempts
                       USING (tenant_id::text=current_setting('rustok.tenant_id',true))
                       WITH CHECK (tenant_id::text=current_setting('rustok.tenant_id',true));
                     CREATE FUNCTION module_restore_version_guard() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$ BEGIN
                       IF TG_OP IN ('INSERT','UPDATE') AND current_setting('transaction_isolation')='read committed' THEN
                         PERFORM 1 FROM module_artifact_data_restore_cleanup_authorizations a
                           JOIN module_artifact_data_snapshot_holds h ON h.tenant_id=a.tenant_id
                             AND h.snapshot_id=a.snapshot_id AND h.holder_kind='restore' AND h.holder_id=a.restore_id
                           WHERE {SCOPE} FOR UPDATE OF h NOWAIT;
                         IF FOUND AND ({ACTIVE}) AND EXISTS (
                           SELECT 1 FROM module_artifact_data_restore_cleanup_authorizations a
                           WHERE {SCOPE} AND a.target_keys_json::jsonb ? NEW.storage_key)
                         THEN
                           IF TG_OP='INSERT' AND NEW.settled_at IS NULL
                             AND NEW.attempt_id<>'00000000-0000-0000-0000-000000000000'
                             AND NEW.executor_id<>'00000000-0000-0000-0000-000000000000'
                             AND NEW.bucket_owner ~ '^[0-9]{{12}}$'
                             AND NEW.bucket ~ '^[a-z0-9][a-z0-9-]+[a-z0-9]$'
                             AND NEW.version_id ~ '^[!-~]+$'
                             AND NEW.plan_digest ~ '^sha256:[0-9a-f]{{64}}$'
                             AND NEW.fence_digest ~ '^sha256:[0-9a-f]{{64}}$'
                             AND NEW.deployment_digest ~ '^sha256:[0-9a-f]{{64}}$'
                             THEN RETURN NEW; END IF;
                           IF TG_OP='UPDATE' AND ({SAME}) AND OLD.settled_at IS NULL AND NEW.settled_at IS NOT NULL
                             AND NEW.settlement_evidence_id<>'00000000-0000-0000-0000-000000000000'
                             AND NEW.settlement_attestor_id<>'00000000-0000-0000-0000-000000000000'
                             AND NEW.settlement_evidence_digest ~ '^sha256:[0-9a-f]{{64}}$'
                             AND ({DISTINCT_EVIDENCE}) THEN RETURN NEW; END IF;
                         END IF;
                       END IF;
                       RAISE EXCEPTION 'Restore version effect invalid or immutable' USING ERRCODE='23514';
                     END $$;
                     CREATE TRIGGER module_restore_version_guard BEFORE INSERT OR UPDATE OR DELETE
                       ON module_artifact_data_restore_version_attempts FOR EACH ROW EXECUTE FUNCTION module_restore_version_guard();
                     CREATE TRIGGER module_restore_version_no_truncate BEFORE TRUNCATE
                       ON module_artifact_data_restore_version_attempts FOR EACH STATEMENT EXECUTE FUNCTION module_restore_version_guard();
                     CREATE FUNCTION module_restore_version_finalization_guard() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$ BEGIN
                       PERFORM 1 FROM module_artifact_data_restore_cleanup_authorizations a
                         JOIN module_artifact_data_snapshot_holds h ON h.tenant_id=a.tenant_id
                           AND h.snapshot_id=a.snapshot_id AND h.holder_kind='restore' AND h.holder_id=a.restore_id
                         WHERE {SCOPE} FOR UPDATE OF h NOWAIT;
                       IF ({PENDING}) THEN RAISE EXCEPTION 'Restore version effect unresolved' USING ERRCODE='23514'; END IF;
                       RETURN NEW;
                     END $$;
                     CREATE TRIGGER module_restore_version_finalization_guard BEFORE INSERT
                       ON module_artifact_data_restore_cancellations FOR EACH ROW EXECUTE FUNCTION module_restore_version_finalization_guard()"
                )).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(&format!(
                    "CREATE TRIGGER module_restore_version_insert BEFORE INSERT ON module_artifact_data_restore_version_attempts
                       WHEN NEW.settled_at IS NOT NULL OR ({DUP}) OR ({PENDING}) OR NOT ({ACTIVE})
                         OR length(NEW.attempt_id)<>36 OR NEW.attempt_id='00000000-0000-0000-0000-000000000000'
                         OR length(NEW.executor_id)<>36 OR NEW.executor_id='00000000-0000-0000-0000-000000000000'
                         OR NEW.bucket_owner GLOB '*[^0-9]*' OR NEW.bucket GLOB '*[^a-z0-9-]*'
                         OR NEW.bucket GLOB '-*' OR NEW.bucket GLOB '*-'
                         OR NEW.version_id GLOB '*[^!-~]*' OR instr(NEW.version_id,char(0))<>0
                         OR substr(NEW.plan_digest,1,7)<>'sha256:' OR substr(NEW.plan_digest,8) GLOB '*[^0-9a-f]*'
                         OR substr(NEW.fence_digest,1,7)<>'sha256:' OR substr(NEW.fence_digest,8) GLOB '*[^0-9a-f]*'
                         OR substr(NEW.deployment_digest,1,7)<>'sha256:' OR substr(NEW.deployment_digest,8) GLOB '*[^0-9a-f]*'
                         OR NOT EXISTS (SELECT 1 FROM module_artifact_data_restore_cleanup_authorizations a,
                           json_each(a.target_keys_json) j WHERE {SCOPE} AND j.type='text' AND j.value=NEW.storage_key)
                       BEGIN SELECT RAISE(ABORT,'Restore version effect admission invalid'); END;
                     CREATE TRIGGER module_restore_version_update BEFORE UPDATE ON module_artifact_data_restore_version_attempts
                       WHEN NOT ({SAME}) OR OLD.settled_at IS NOT NULL OR NEW.settled_at IS NULL OR NOT ({ACTIVE})
                         OR length(NEW.settlement_evidence_id)<>36 OR NEW.settlement_evidence_id='00000000-0000-0000-0000-000000000000'
                         OR length(NEW.settlement_attestor_id)<>36 OR NEW.settlement_attestor_id='00000000-0000-0000-0000-000000000000'
                         OR substr(NEW.settlement_evidence_digest,1,7)<>'sha256:'
                         OR substr(NEW.settlement_evidence_digest,8) GLOB '*[^0-9a-f]*'
                         OR NOT ({DISTINCT_EVIDENCE})
                         OR EXISTS (SELECT 1 FROM module_artifact_data_restore_version_attempts e
                           WHERE e.settlement_evidence_id=NEW.settlement_evidence_id
                              OR e.settlement_evidence_digest=NEW.settlement_evidence_digest)
                       BEGIN SELECT RAISE(ABORT,'Restore version effect immutable'); END;
                     CREATE TRIGGER module_restore_version_delete BEFORE DELETE ON module_artifact_data_restore_version_attempts
                       BEGIN SELECT RAISE(ABORT,'Restore version effect permanent'); END;
                     CREATE TRIGGER module_restore_version_finalization_guard BEFORE INSERT ON module_artifact_data_restore_cancellations
                       WHEN ({PENDING}) BEGIN SELECT RAISE(ABORT,'Restore version effect unresolved'); END"
                )).await?;
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "Restore version effect history cannot be discarded safely".into(),
        ))
    }
}
