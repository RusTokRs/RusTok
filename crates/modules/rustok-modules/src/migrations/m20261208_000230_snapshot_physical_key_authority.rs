//! Snapshot and restore copies share the permanent physical-key authority.
use sea_orm::{ConnectionTrait, Statement};
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

const KNOWN_KEYS: &str = r#"
    SELECT storage_key, tenant_id, data_owner_id, namespace_instance_id, 1 AS is_published
      FROM module_artifact_data_objects
    UNION ALL
    SELECT storage_key, tenant_id, data_owner_id, namespace_instance_id, 1
      FROM module_artifact_data_object_operations
    UNION ALL
    SELECT storage_key, tenant_id, data_owner_id, namespace_instance_id, 1
      FROM module_artifact_data_object_gc_candidates
    UNION ALL
    SELECT chunk.storage_key, session.tenant_id, session.data_owner_id,
           session.namespace_instance_id, 1
      FROM module_artifact_data_object_upload_chunks chunk
      JOIN module_artifact_data_object_upload_sessions session
        ON session.tenant_id = chunk.tenant_id AND session.session_id = chunk.session_id
    UNION ALL
    SELECT snapshot_object.source_storage_key, snapshot.tenant_id, snapshot.data_owner_id,
           snapshot.namespace_instance_id, 1
      FROM module_artifact_data_snapshot_objects snapshot_object
      JOIN module_artifact_data_snapshots snapshot
        ON snapshot.tenant_id = snapshot_object.tenant_id
       AND snapshot.snapshot_id = snapshot_object.snapshot_id
    UNION ALL
    SELECT snapshot_object.snapshot_storage_key, snapshot.tenant_id, snapshot.data_owner_id,
           snapshot.namespace_instance_id, 1
      FROM module_artifact_data_snapshot_objects snapshot_object
      JOIN module_artifact_data_snapshots snapshot
        ON snapshot.tenant_id = snapshot_object.tenant_id
       AND snapshot.snapshot_id = snapshot_object.snapshot_id
     WHERE snapshot_object.snapshot_storage_key IS NOT NULL
    UNION ALL
    SELECT intent.source_storage_key, intent.tenant_id, intent.data_owner_id,
           intent.source_namespace_instance_id, 1
      FROM module_artifact_data_snapshot_copy_intents intent
    UNION ALL
    SELECT intent.target_storage_key, intent.tenant_id, intent.data_owner_id,
           intent.namespace_instance_id,
           CASE WHEN intent.status = 'committed' THEN 1 ELSE 0 END
      FROM module_artifact_data_snapshot_copy_intents intent
"#;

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

        match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(
                    "ALTER TABLE module_artifact_data_physical_keys
                       ADD COLUMN retired_at TIMESTAMPTZ NULL;
                     ALTER TABLE module_artifact_data_physical_keys
                       ADD CONSTRAINT module_artifact_data_physical_keys_retired_check
                       CHECK (retired_at IS NULL OR state = 'published');
                     CREATE OR REPLACE FUNCTION module_artifact_data_physical_key_guard()
                       RETURNS TRIGGER LANGUAGE plpgsql AS $$ BEGIN
                         IF TG_OP = 'INSERT' THEN
                           IF NEW.state = 'reserved' AND NEW.retired_at IS NULL THEN
                             RETURN NEW;
                           END IF;
                         ELSIF TG_OP = 'UPDATE' THEN
                           IF ROW(NEW.storage_key, NEW.tenant_id, NEW.data_owner_id, NEW.namespace_instance_id)
                             IS NOT DISTINCT FROM ROW(OLD.storage_key, OLD.tenant_id, OLD.data_owner_id, OLD.namespace_instance_id)
                             AND (
                               (OLD.state = 'reserved' AND NEW.state = 'published'
                                 AND OLD.retired_at IS NULL AND NEW.retired_at IS NULL)
                               OR
                               (OLD.state = 'published' AND NEW.state = 'published'
                                 AND OLD.retired_at IS NULL AND NEW.retired_at IS NOT NULL)
                             )
                           THEN RETURN NEW; END IF;
                         END IF;
                         RAISE EXCEPTION 'Physical object allocation is permanent' USING ERRCODE = '23514';
                       END $$;
                     ALTER TABLE module_artifact_data_snapshot_copy_intents
                       ADD COLUMN source_namespace_instance_id UUID NULL;
"
                ).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(
                    "ALTER TABLE module_artifact_data_physical_keys
                       ADD COLUMN retired_at TEXT NULL
                       CHECK (retired_at IS NULL OR state = 'published');
                     DROP TRIGGER module_artifact_data_physical_key_update_guard;
                     CREATE TRIGGER module_artifact_data_physical_key_update_guard
                       BEFORE UPDATE ON module_artifact_data_physical_keys
                       WHEN NEW.storage_key IS NOT OLD.storage_key
                         OR NEW.tenant_id IS NOT OLD.tenant_id
                         OR NEW.data_owner_id IS NOT OLD.data_owner_id
                         OR NEW.namespace_instance_id IS NOT OLD.namespace_instance_id
                         OR NOT (
                           (OLD.state = 'reserved' AND NEW.state = 'published'
                             AND OLD.retired_at IS NULL AND NEW.retired_at IS NULL)
                           OR
                           (OLD.state = 'published' AND NEW.state = 'published'
                             AND OLD.retired_at IS NULL AND NEW.retired_at IS NOT NULL)
                         )
                       BEGIN SELECT RAISE(ABORT, 'Physical object allocation is permanent'); END;
                     ALTER TABLE module_artifact_data_snapshot_copy_intents
                       ADD COLUMN source_namespace_instance_id TEXT NULL;
",
                )
                .await?;
            }
        }

        db.execute_unprepared(
            "UPDATE module_artifact_data_snapshot_copy_intents
             SET source_namespace_instance_id = CASE
               WHEN operation_kind = 'snapshot' THEN namespace_instance_id
               ELSE COALESCE(
                 (SELECT snapshot.namespace_instance_id
                    FROM module_artifact_data_snapshots snapshot
                   WHERE snapshot.tenant_id = module_artifact_data_snapshot_copy_intents.tenant_id
                     AND snapshot.snapshot_id = module_artifact_data_snapshot_copy_intents.snapshot_id),
                 (SELECT source.namespace_instance_id
                    FROM module_artifact_data_snapshot_copy_intents source
                   WHERE source.tenant_id = module_artifact_data_snapshot_copy_intents.tenant_id
                     AND source.snapshot_id = module_artifact_data_snapshot_copy_intents.snapshot_id
                     AND source.operation_kind = 'snapshot'
                     AND source.object_name = module_artifact_data_snapshot_copy_intents.object_name)
               )
             END
             WHERE source_namespace_instance_id IS NULL"
        ).await?;

        let missing_source_scope_sql = match backend {
            SupportedBackend::Postgres => {
                "SELECT 1 AS present FROM module_artifact_data_snapshot_copy_intents
                 WHERE source_namespace_instance_id IS NULL
                    OR source_namespace_instance_id = '00000000-0000-0000-0000-000000000000'
                 LIMIT 1"
            }
            SupportedBackend::Sqlite => {
                "SELECT 1 AS present FROM module_artifact_data_snapshot_copy_intents
                 WHERE source_namespace_instance_id IS NULL
                    OR source_namespace_instance_id = '00000000-0000-0000-0000-000000000000'
                 LIMIT 1"
            }
        };
        let missing_source_scope = db
            .query_one_raw(Statement::from_string(
                backend.db_backend(),
                missing_source_scope_sql,
            ))
            .await?;
        if missing_source_scope.is_some() {
            return Err(DbErr::Migration(
                "snapshot copy intent source namespace cannot be reconstructed safely".into(),
            ));
        }

        match backend {
            SupportedBackend::Postgres => {
                let source_guard = "CREATE FUNCTION module_artifact_data_snapshot_copy_source_guard()
                       RETURNS TRIGGER LANGUAGE plpgsql AS $guard$ BEGIN
                         IF NEW.source_namespace_instance_id IS DISTINCT FROM OLD.source_namespace_instance_id THEN
                           RAISE EXCEPTION 'Snapshot copy source identity is immutable' USING ERRCODE = '23514';
                         END IF;
                         RETURN NEW;
                       END; $guard$;
                     CREATE TRIGGER module_artifact_data_snapshot_copy_source_guard
                       BEFORE UPDATE OF source_namespace_instance_id
                       ON module_artifact_data_snapshot_copy_intents
                       FOR EACH ROW EXECUTE FUNCTION module_artifact_data_snapshot_copy_source_guard()";
                db.execute_unprepared(
                    "ALTER TABLE module_artifact_data_snapshot_copy_intents
                       ALTER COLUMN source_namespace_instance_id SET NOT NULL;
                     ALTER TABLE module_artifact_data_snapshot_copy_intents
                       ADD CONSTRAINT module_artifact_data_snapshot_copy_intents_source_namespace_check
                       CHECK (source_namespace_instance_id <> '00000000-0000-0000-0000-000000000000')"
                ).await?;
                db.execute_unprepared(source_guard).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(
                    "CREATE TRIGGER module_artifact_data_snapshot_copy_intents_source_scope_insert
                       BEFORE INSERT ON module_artifact_data_snapshot_copy_intents
                       WHEN NEW.source_namespace_instance_id IS NULL
                         OR NEW.source_namespace_instance_id = '00000000-0000-0000-0000-000000000000'
                       BEGIN SELECT RAISE(ABORT, 'Snapshot copy source namespace is required'); END;
                     CREATE TRIGGER module_artifact_data_snapshot_copy_source_guard
                       BEFORE UPDATE OF source_namespace_instance_id
                       ON module_artifact_data_snapshot_copy_intents
                       WHEN NEW.source_namespace_instance_id IS NULL
                         OR NEW.source_namespace_instance_id = '00000000-0000-0000-0000-000000000000'
                         OR NEW.source_namespace_instance_id IS NOT OLD.source_namespace_instance_id
                       BEGIN SELECT RAISE(ABORT, 'Snapshot copy source identity is immutable'); END"
                ).await?;
            }
        }

        let invalid_copy_scope = db
            .query_one_raw(Statement::from_string(
                backend.db_backend(),
                "SELECT 1 AS present
                   FROM module_artifact_data_snapshot_copy_intents intent
                  WHERE (intent.operation_kind = 'snapshot'
                         AND intent.source_namespace_instance_id <> intent.namespace_instance_id)
                     OR (intent.operation_kind = 'restore'
                         AND intent.source_namespace_instance_id = intent.namespace_instance_id)
                     OR (intent.operation_kind = 'snapshot' AND EXISTS (
                           SELECT 1 FROM module_artifact_data_snapshots snapshot
                            WHERE snapshot.tenant_id = intent.tenant_id
                              AND snapshot.snapshot_id = intent.operation_id
                              AND snapshot.namespace_instance_id <> intent.namespace_instance_id
                         ))
                     OR (intent.operation_kind = 'restore' AND EXISTS (
                           SELECT 1 FROM module_artifact_data_snapshots snapshot
                            WHERE snapshot.tenant_id = intent.tenant_id
                              AND snapshot.snapshot_id = intent.snapshot_id
                              AND snapshot.namespace_instance_id <> intent.source_namespace_instance_id
                         ))
                     OR (intent.operation_kind = 'restore' AND EXISTS (
                           SELECT 1 FROM module_artifact_data_snapshot_copy_intents source_intent
                            WHERE source_intent.tenant_id = intent.tenant_id
                              AND source_intent.operation_kind = 'snapshot'
                              AND source_intent.operation_id = intent.snapshot_id
                              AND source_intent.object_name = intent.object_name
                              AND source_intent.namespace_instance_id <> intent.source_namespace_instance_id
                         ))
                  LIMIT 1",
            ))
            .await?;
        if invalid_copy_scope.is_some() {
            return Err(DbErr::Migration(
                "snapshot copy intent source and destination namespaces are invalid".into(),
            ));
        }

        let aliased_snapshot_key = db
            .query_one_raw(Statement::from_string(
                backend.db_backend(),
                "SELECT 1 AS present
                   FROM module_artifact_data_snapshot_copy_intents
                  WHERE source_storage_key = target_storage_key
                 UNION ALL
                 SELECT 1 AS present
                   FROM module_artifact_data_snapshot_objects
                  WHERE snapshot_storage_key IS NOT NULL
                    AND source_storage_key = snapshot_storage_key
                 LIMIT 1",
            ))
            .await?;
        if aliased_snapshot_key.is_some() {
            return Err(DbErr::Migration(
                "snapshot copy source and destination resolve to the same physical key".into(),
            ));
        }

        let duplicate_physical_use = db
            .query_one_raw(Statement::from_string(
                backend.db_backend(),
                "SELECT 1 AS present
                   FROM module_artifact_data_object_operations
                  GROUP BY storage_key HAVING COUNT(*) > 1
                 UNION ALL
                 SELECT 1 AS present
                   FROM module_artifact_data_object_upload_chunks
                  GROUP BY storage_key HAVING COUNT(*) > 1
                 UNION ALL
                 SELECT 1 AS present
                   FROM module_artifact_data_snapshot_copy_intents
                  GROUP BY target_storage_key HAVING COUNT(*) > 1
                 UNION ALL
                 SELECT 1 AS present
                   FROM module_artifact_data_snapshot_objects
                  WHERE snapshot_storage_key IS NOT NULL
                  GROUP BY snapshot_storage_key HAVING COUNT(*) > 1
                 UNION ALL
                 SELECT 1 AS present
                   FROM module_artifact_data_snapshot_objects snapshot_object
                   JOIN module_artifact_data_objects object
                     ON object.storage_key = snapshot_object.snapshot_storage_key
                 UNION ALL
                 SELECT 1 AS present
                   FROM module_artifact_data_snapshot_objects snapshot_object
                   JOIN module_artifact_data_object_operations operation
                     ON operation.storage_key = snapshot_object.snapshot_storage_key
                 UNION ALL
                 SELECT 1 AS present
                   FROM module_artifact_data_snapshot_objects snapshot_object
                   JOIN module_artifact_data_object_upload_chunks chunk
                     ON chunk.storage_key = snapshot_object.snapshot_storage_key
                 UNION ALL
                 SELECT 1 AS present
                   FROM module_artifact_data_snapshot_objects snapshot_object
                   JOIN module_artifact_data_object_gc_candidates candidate
                     ON candidate.storage_key = snapshot_object.snapshot_storage_key
                 UNION ALL
                 SELECT 1 AS present
                   FROM module_artifact_data_snapshot_objects snapshot_target
                   JOIN module_artifact_data_snapshot_objects source_reference
                     ON source_reference.source_storage_key = snapshot_target.snapshot_storage_key
                 UNION ALL
                 SELECT 1 AS present
                   FROM module_artifact_data_snapshot_objects snapshot_target
                   JOIN module_artifact_data_snapshot_copy_intents source_intent
                     ON source_intent.source_storage_key = snapshot_target.snapshot_storage_key
                    AND source_intent.operation_kind = 'snapshot'
                 UNION ALL
                 SELECT 1 AS present
                   FROM module_artifact_data_snapshot_copy_intents intent
                   JOIN module_artifact_data_snapshot_objects snapshot_object
                     ON snapshot_object.tenant_id = intent.tenant_id
                    AND snapshot_object.snapshot_id = intent.operation_id
                    AND snapshot_object.object_name = intent.object_name
                  WHERE intent.operation_kind = 'snapshot'
                    AND snapshot_object.snapshot_storage_key IS NOT NULL
                    AND snapshot_object.snapshot_storage_key <> intent.target_storage_key
                 LIMIT 1",
            ))
            .await?;
        if duplicate_physical_use.is_some() {
            return Err(DbErr::Migration(
                "a physical key is reused by multiple object, chunk, or snapshot generations"
                    .into(),
            ));
        }

        let conflict_sql = format!(
            "WITH known_keys AS ({KNOWN_KEYS})
             SELECT 1 AS present
               FROM known_keys left_key
               JOIN known_keys right_key
                 ON right_key.storage_key = left_key.storage_key
                AND (right_key.tenant_id <> left_key.tenant_id
                  OR right_key.data_owner_id <> left_key.data_owner_id
                  OR right_key.namespace_instance_id <> left_key.namespace_instance_id)
             UNION ALL
             SELECT 1 AS present
               FROM known_keys known
               JOIN module_artifact_data_physical_keys allocated
                 ON allocated.storage_key = known.storage_key
              WHERE allocated.tenant_id <> known.tenant_id
                 OR allocated.data_owner_id <> known.data_owner_id
                 OR allocated.namespace_instance_id <> known.namespace_instance_id
             LIMIT 1"
        );
        let conflicting_identity = db
            .query_one_raw(Statement::from_string(backend.db_backend(), conflict_sql))
            .await?;
        if conflicting_identity.is_some() {
            return Err(DbErr::Migration(
                "one physical storage key is associated with multiple owner namespaces".into(),
            ));
        }

        let registry_conflict_sql = format!(
            "WITH known_keys AS ({KNOWN_KEYS})
             SELECT 1 AS present
               FROM known_keys known
               JOIN module_artifact_data_physical_keys physical_key
                 ON physical_key.storage_key = known.storage_key
              WHERE physical_key.tenant_id <> known.tenant_id
                 OR physical_key.data_owner_id <> known.data_owner_id
                 OR physical_key.namespace_instance_id <> known.namespace_instance_id
              LIMIT 1"
        );
        let registry_conflict = db
            .query_one_raw(Statement::from_string(
                backend.db_backend(),
                registry_conflict_sql,
            ))
            .await?;
        if registry_conflict.is_some() {
            return Err(DbErr::Migration(
                "a historical physical key is already allocated to another owner namespace".into(),
            ));
        }

        let reserve_sql = format!(
            "WITH known_keys AS ({KNOWN_KEYS})
             INSERT INTO module_artifact_data_physical_keys
               (storage_key, tenant_id, data_owner_id, namespace_instance_id, state)
             SELECT storage_key, tenant_id, data_owner_id, namespace_instance_id, 'reserved'
               FROM known_keys
              WHERE NOT EXISTS (
                SELECT 1 FROM module_artifact_data_physical_keys allocated
                 WHERE allocated.storage_key = known_keys.storage_key
              )
              GROUP BY storage_key, tenant_id, data_owner_id, namespace_instance_id"
        );
        db.execute_raw(Statement::from_string(backend.db_backend(), reserve_sql))
            .await?;

        let publish_sql = format!(
            "WITH known_keys AS ({KNOWN_KEYS})
             UPDATE module_artifact_data_physical_keys
                SET state = 'published'
              WHERE state = 'reserved' AND retired_at IS NULL
                AND storage_key IN (
                  SELECT storage_key FROM known_keys WHERE is_published = 1
                )"
        );
        db.execute_raw(Statement::from_string(backend.db_backend(), publish_sql))
            .await?;

        let collecting_without_work = db
            .query_one_raw(Statement::from_string(
                backend.db_backend(),
                "SELECT 1 AS present
                   FROM module_artifact_data_snapshots snapshot
                   LEFT JOIN module_artifact_data_snapshot_collections collection
                     ON collection.tenant_id = snapshot.tenant_id
                    AND collection.snapshot_id = snapshot.snapshot_id
                  WHERE snapshot.status = 'collecting'
                    AND (collection.collection_id IS NULL OR collection.completed_at IS NOT NULL)
                  LIMIT 1",
            ))
            .await?;
        if collecting_without_work.is_some() {
            return Err(DbErr::Migration(
                "collecting snapshot has no resumable collection record".into(),
            ));
        }

        let unresolved_collecting_key = db
            .query_one_raw(Statement::from_string(
                backend.db_backend(),
                "SELECT 1 AS present
                   FROM module_artifact_data_snapshots snapshot
                   JOIN module_artifact_data_snapshot_objects snapshot_object
                     ON snapshot_object.tenant_id = snapshot.tenant_id
                    AND snapshot_object.snapshot_id = snapshot.snapshot_id
                   LEFT JOIN module_artifact_data_physical_keys physical_key
                     ON physical_key.storage_key = snapshot_object.snapshot_storage_key
                    AND physical_key.tenant_id = snapshot.tenant_id
                    AND physical_key.data_owner_id = snapshot.data_owner_id
                    AND physical_key.namespace_instance_id = snapshot.namespace_instance_id
                  WHERE snapshot.status = 'collecting'
                    AND (snapshot_object.snapshot_storage_key IS NULL
                      OR physical_key.storage_key IS NULL
                      OR physical_key.state <> 'published')
                  LIMIT 1",
            ))
            .await?;
        if unresolved_collecting_key.is_some() {
            return Err(DbErr::Migration(
                "collecting snapshot has no published physical-key authority".into(),
            ));
        }

        // Pre-existing collecting snapshots already carry a committed,
        // authorized destructive decision. Drain old collectors before this
        // migration; then retire their keys so resumed workers can safely
        // accept NotFound without permitting any later rewrite.
        let retire_collecting_sql = format!(
            "UPDATE module_artifact_data_physical_keys
                SET retired_at = {}
              WHERE state = 'published' AND retired_at IS NULL
                AND storage_key IN (
                  SELECT snapshot_object.snapshot_storage_key
                    FROM module_artifact_data_snapshot_objects snapshot_object
                    JOIN module_artifact_data_snapshots snapshot
                      ON snapshot.tenant_id = snapshot_object.tenant_id
                     AND snapshot.snapshot_id = snapshot_object.snapshot_id
                    JOIN module_artifact_data_snapshot_collections collection
                      ON collection.tenant_id = snapshot.tenant_id
                     AND collection.snapshot_id = snapshot.snapshot_id
                     AND collection.completed_at IS NULL
                   WHERE snapshot.status = 'collecting'
                     AND snapshot_object.snapshot_storage_key IS NOT NULL
                )",
            match backend {
                SupportedBackend::Postgres => "CURRENT_TIMESTAMP",
                SupportedBackend::Sqlite => "CURRENT_TIMESTAMP",
            }
        );
        db.execute_raw(Statement::from_string(
            backend.db_backend(),
            retire_collecting_sql,
        ))
        .await?;

        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "physical object identity and retirement history cannot be rolled back safely".into(),
        ))
    }
}
