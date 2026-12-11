//! Bind maintenance namespace copies to permanent physical allocations.
use sea_orm::{ConnectionTrait, Statement};
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

const COPY_KEYS: &str = "
    SELECT source_storage_key AS storage_key, tenant_id, data_owner_id,
           source_namespace_instance_id AS namespace_instance_id, 1 AS is_published
      FROM module_artifact_data_object_copy_operations
    UNION ALL
    SELECT target_storage_key, tenant_id, data_owner_id,
           target_namespace_instance_id,
           CASE WHEN status='checkpointed' THEN 1 ELSE 0 END
      FROM module_artifact_data_object_copy_operations";

#[::async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = SupportedBackend::new(manager.get_database_backend())?;

        // Old writers and collectors must be drained before this cutover.
        // An unresolved historical collision is not proof of allocation.
        let conflict = format!(
            "WITH copy_keys AS ({COPY_KEYS})
             SELECT 1 AS present FROM copy_keys a
             JOIN copy_keys b ON a.storage_key=b.storage_key
              AND (a.tenant_id<>b.tenant_id OR a.data_owner_id<>b.data_owner_id
                OR a.namespace_instance_id<>b.namespace_instance_id)
             UNION ALL
             SELECT 1 FROM copy_keys copy
             JOIN module_artifact_data_physical_keys physical
               ON physical.storage_key=copy.storage_key
             WHERE physical.tenant_id<>copy.tenant_id
                OR physical.data_owner_id<>copy.data_owner_id
                OR physical.namespace_instance_id<>copy.namespace_instance_id
                OR (copy.is_published=1 AND physical.state<>'published')
             LIMIT 1"
        );
        if db
            .query_one_raw(Statement::from_string(backend.db_backend(), conflict))
            .await?
            .is_some()
        {
            return Err(DbErr::Migration(
                "Object migration physical scope conflict".into(),
            ));
        }

        let ambiguous = db.query_one_raw(Statement::from_string(
            backend.db_backend(),
            "SELECT 1 AS present FROM module_artifact_data_object_copy_operations copy
             JOIN module_artifact_data_object_migration_operations parent
               ON parent.operation_id=copy.migration_operation_id
             WHERE copy.source_storage_key=copy.target_storage_key
                OR (copy.status='intent' AND parent.status<>'preparing')
                OR (copy.status='checkpointed' AND parent.status<>'committed')
                OR (copy.status='intent' AND (
                    EXISTS (SELECT 1 FROM module_artifact_data_physical_keys physical
                            WHERE physical.storage_key=copy.target_storage_key)
                    OR EXISTS (SELECT 1 FROM module_artifact_data_object_gc_candidates gc
                               WHERE gc.storage_key=copy.target_storage_key)
                    OR EXISTS (SELECT 1 FROM module_artifact_data_object_copy_operations other
                               WHERE other.source_storage_key=copy.target_storage_key)
                    OR NOT EXISTS (
                        SELECT 1 FROM module_artifact_data_objects source
                        JOIN module_artifact_data_physical_keys physical
                          ON physical.storage_key=source.storage_key
                         AND physical.tenant_id=source.tenant_id
                         AND physical.data_owner_id=source.data_owner_id
                         AND physical.namespace_instance_id=source.namespace_instance_id
                        WHERE source.tenant_id=copy.tenant_id AND source.data_owner_id=copy.data_owner_id
                          AND source.namespace_instance_id=copy.source_namespace_instance_id
                          AND source.object_name=copy.object_name AND source.storage_key=copy.source_storage_key
                          AND source.digest_sha256=copy.digest_sha256 AND source.size_bytes=copy.size_bytes
                          AND physical.state='published' AND physical.retired_at IS NULL)))
             UNION ALL
             SELECT 1 FROM module_artifact_data_object_migration_operations
              WHERE status='committing'
             UNION ALL
             SELECT 1 FROM module_artifact_data_object_copy_operations copy
             JOIN module_artifact_data_physical_keys physical
               ON physical.storage_key=copy.target_storage_key
             WHERE copy.status='checkpointed' AND physical.state<>'published'
             UNION ALL
             SELECT 1 FROM module_artifact_data_object_copy_operations copy
             JOIN module_artifact_data_objects object ON object.storage_key=copy.target_storage_key
             WHERE copy.status<>'checkpointed'
                OR object.tenant_id<>copy.tenant_id OR object.data_owner_id<>copy.data_owner_id
                OR object.namespace_instance_id<>copy.target_namespace_instance_id
                OR object.object_name<>copy.object_name
                OR object.digest_sha256<>copy.digest_sha256 OR object.size_bytes<>copy.size_bytes
             UNION ALL
             SELECT 1 FROM module_artifact_data_object_copy_operations copy
             JOIN module_artifact_data_object_operations object ON object.storage_key=copy.target_storage_key
             UNION ALL
             SELECT 1 FROM module_artifact_data_object_copy_operations copy
             JOIN module_artifact_data_object_upload_chunks chunk ON chunk.storage_key=copy.target_storage_key
             UNION ALL
             SELECT 1 FROM module_artifact_data_object_copy_operations copy
             JOIN module_artifact_data_snapshot_objects snapshot ON snapshot.snapshot_storage_key=copy.target_storage_key
             UNION ALL
             SELECT 1 FROM module_artifact_data_object_copy_operations copy
             JOIN module_artifact_data_snapshot_copy_intents intent ON intent.target_storage_key=copy.target_storage_key
             LIMIT 1",
        )).await?;
        if ambiguous.is_some() {
            return Err(DbErr::Migration(
                "Object migration physical history requires offline reconciliation".into(),
            ));
        }

        // Do not attempt duplicate INSERTs: SQLite's permanent-key BEFORE
        // INSERT guard rejects them even if ON CONFLICT DO NOTHING is present.
        db.execute_raw(Statement::from_string(
            backend.db_backend(),
            format!(
                "WITH copy_keys AS ({COPY_KEYS})
             INSERT INTO module_artifact_data_physical_keys
               (storage_key,tenant_id,data_owner_id,namespace_instance_id,state)
             SELECT storage_key,tenant_id,data_owner_id,namespace_instance_id,'reserved'
               FROM copy_keys copy
              WHERE NOT EXISTS (SELECT 1 FROM module_artifact_data_physical_keys physical
                                WHERE physical.storage_key=copy.storage_key)
              GROUP BY storage_key,tenant_id,data_owner_id,namespace_instance_id"
            ),
        ))
        .await?;
        db.execute_raw(Statement::from_string(
            backend.db_backend(),
            format!(
                "WITH copy_keys AS ({COPY_KEYS})
             UPDATE module_artifact_data_physical_keys SET state='published'
              WHERE state='reserved' AND retired_at IS NULL
                AND storage_key IN (SELECT storage_key FROM copy_keys WHERE is_published=1)"
            ),
        ))
        .await?;

        // Physical identity admission is a database invariant; the Rust owner
        // still owns authorization, byte verification and workflow transitions.
        let invalid_source = "NOT EXISTS (
            SELECT 1 FROM module_artifact_data_physical_keys physical
             WHERE physical.storage_key=NEW.source_storage_key
               AND physical.tenant_id=NEW.tenant_id AND physical.data_owner_id=NEW.data_owner_id
               AND physical.namespace_instance_id=NEW.source_namespace_instance_id
               AND physical.state='published' AND physical.retired_at IS NULL)";
        let invalid_target = |state: &str| {
            format!(
                "NOT EXISTS (
                SELECT 1 FROM module_artifact_data_physical_keys physical
                 WHERE physical.storage_key=NEW.target_storage_key
                   AND physical.tenant_id=NEW.tenant_id AND physical.data_owner_id=NEW.data_owner_id
                   AND physical.namespace_instance_id=NEW.target_namespace_instance_id
                   AND physical.state='{state}' AND physical.retired_at IS NULL)"
            )
        };
        let invalid_insert = format!(
            "NEW.status<>'intent' OR NEW.source_storage_key=NEW.target_storage_key
               OR {invalid_source} OR {}",
            invalid_target("reserved")
        );
        let invalid_update = invalid_target("published");

        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(&format!(
                    "CREATE FUNCTION module_artifact_data_object_copy_physical_guard()
                       RETURNS TRIGGER LANGUAGE plpgsql AS $$ BEGIN
                         IF TG_OP='INSERT' THEN
                           IF {invalid_insert} THEN
                             RAISE EXCEPTION 'Object copy has no reserved physical identity' USING ERRCODE='23514';
                           END IF;
                         ELSIF NEW.status='checkpointed' AND ({invalid_update}) THEN
                           RAISE EXCEPTION 'Object copy has no published physical identity' USING ERRCODE='23514';
                         END IF;
                         RETURN NEW;
                       END $$;
                     CREATE TRIGGER module_artifact_data_object_copy_physical_guard
                       BEFORE INSERT OR UPDATE ON module_artifact_data_object_copy_operations
                       FOR EACH ROW EXECUTE FUNCTION module_artifact_data_object_copy_physical_guard()"
                )).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(&format!(
                    "CREATE TRIGGER module_artifact_data_object_copy_physical_insert
                       BEFORE INSERT ON module_artifact_data_object_copy_operations
                       WHEN {invalid_insert} OR EXISTS (
                         SELECT 1 FROM module_artifact_data_object_copy_operations copy
                          WHERE copy.operation_id=NEW.operation_id
                             OR copy.target_storage_key=NEW.target_storage_key
                             OR (copy.migration_operation_id=NEW.migration_operation_id
                                 AND copy.object_name=NEW.object_name))
                       BEGIN SELECT RAISE(ABORT,'Object copy has no new reserved physical identity'); END;
                     CREATE TRIGGER module_artifact_data_object_copy_physical_update
                       BEFORE UPDATE ON module_artifact_data_object_copy_operations
                       WHEN NEW.status='checkpointed' AND ({invalid_update})
                       BEGIN SELECT RAISE(ABORT,'Object copy has no published physical identity'); END"
                )).await?;
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "Object migration physical history cannot be removed safely".into(),
        ))
    }
}
