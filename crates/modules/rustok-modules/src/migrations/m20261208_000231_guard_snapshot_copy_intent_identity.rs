//! Immutable physical identity and monotonic lifecycle for snapshot-copy intents.
use sea_orm::{ConnectionTrait, Statement};
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[::async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        match SupportedBackend::new(manager.get_database_backend())? {
            SupportedBackend::Postgres => {
                db.execute_unprepared(
                    "UPDATE module_artifact_data_snapshot_copy_intents
                     SET committed_at = created_at
                     WHERE status = 'committed' AND committed_at IS NULL",
                )
                .await?;
                let invalid = db
                    .query_one_raw(Statement::from_string(
                        manager.get_database_backend(),
                        "SELECT 1 AS present
                         FROM module_artifact_data_snapshot_copy_intents
                         WHERE (status = 'committed' AND committed_at IS NULL)
                            OR (status <> 'committed' AND committed_at IS NOT NULL)
                         LIMIT 1",
                    ))
                    .await?;
                if invalid.is_some() {
                    return Err(DbErr::Migration(
                        "snapshot copy intent lifecycle timestamps are inconsistent".into(),
                    ));
                }
                db.execute_unprepared(
                    "DROP TRIGGER IF EXISTS module_artifact_data_snapshot_copy_source_update_guard
                       ON module_artifact_data_snapshot_copy_intents;
                     CREATE FUNCTION module_artifact_data_snapshot_copy_intent_guard()
                       RETURNS TRIGGER LANGUAGE plpgsql AS $guard$ BEGIN
                         IF TG_OP = 'INSERT' THEN
                           IF NEW.status <> 'intent' OR NEW.committed_at IS NOT NULL THEN
                             RAISE EXCEPTION 'Snapshot copy intent must begin in intent state'
                               USING ERRCODE = '23514';
                           END IF;
                           IF EXISTS (
                             SELECT 1 FROM module_artifact_data_snapshot_copy_intents copy_intent
                              WHERE copy_intent.intent_id = NEW.intent_id
                                 OR (copy_intent.tenant_id = NEW.tenant_id
                                     AND copy_intent.data_owner_id = NEW.data_owner_id
                                     AND copy_intent.namespace_instance_id = NEW.namespace_instance_id
                                     AND copy_intent.operation_id = NEW.operation_id
                                     AND copy_intent.operation_kind = NEW.operation_kind
                                     AND copy_intent.object_name = NEW.object_name)
                           ) THEN
                             RETURN NULL;
                           END IF;
                           RETURN NEW;
                         END IF;
                         IF TG_OP = 'DELETE' THEN
                           RAISE EXCEPTION 'Snapshot copy intent identity is permanent'
                             USING ERRCODE = '23514';
                         END IF;
                         IF ROW(
                           NEW.intent_id, NEW.tenant_id, NEW.data_owner_id,
                           NEW.namespace_instance_id, NEW.source_namespace_instance_id,
                           NEW.snapshot_id, NEW.operation_id, NEW.operation_request_digest,
                           NEW.request_digest, NEW.operation_kind, NEW.object_name,
                           NEW.source_storage_key, NEW.target_storage_key,
                           NEW.digest_sha256, NEW.size_bytes, NEW.created_at
                         ) IS DISTINCT FROM ROW(
                           OLD.intent_id, OLD.tenant_id, OLD.data_owner_id,
                           OLD.namespace_instance_id, OLD.source_namespace_instance_id,
                           OLD.snapshot_id, OLD.operation_id, OLD.operation_request_digest,
                           OLD.request_digest, OLD.operation_kind, OLD.object_name,
                           OLD.source_storage_key, OLD.target_storage_key,
                           OLD.digest_sha256, OLD.size_bytes, OLD.created_at
                         ) THEN
                           RAISE EXCEPTION 'Snapshot copy intent identity is immutable'
                             USING ERRCODE = '23514';
                         END IF;
                         IF NOT (
                           (OLD.status = 'intent' AND NEW.status IN ('intent', 'staging'))
                           OR (OLD.status = 'staging' AND NEW.status IN ('staging', 'committed'))
                           OR (OLD.status = 'committed' AND NEW.status = 'committed')
                         ) THEN
                           RAISE EXCEPTION 'Snapshot copy intent status cannot move backwards'
                             USING ERRCODE = '23514';
                         END IF;
                         IF (NEW.status = 'committed' AND NEW.committed_at IS NULL)
                            OR (NEW.status <> 'committed' AND NEW.committed_at IS NOT NULL)
                            OR NOT (
                              NEW.committed_at IS NOT DISTINCT FROM OLD.committed_at
                              OR (OLD.committed_at IS NULL
                                  AND NEW.status = 'committed'
                                  AND NEW.committed_at IS NOT NULL)
                            ) THEN
                           RAISE EXCEPTION 'Snapshot copy intent commit timestamp is immutable'
                             USING ERRCODE = '23514';
                         END IF;
                         RETURN NEW;
                       END; $guard$;
                     CREATE TRIGGER module_artifact_data_snapshot_copy_intent_guard
                       BEFORE INSERT OR UPDATE OR DELETE ON module_artifact_data_snapshot_copy_intents
                       FOR EACH ROW EXECUTE FUNCTION module_artifact_data_snapshot_copy_intent_guard()"
                ).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(
                    "UPDATE module_artifact_data_snapshot_copy_intents
                     SET committed_at = created_at
                     WHERE status = 'committed' AND committed_at IS NULL",
                )
                .await?;
                let invalid = db
                    .query_one_raw(Statement::from_string(
                        manager.get_database_backend(),
                        "SELECT 1 AS present
                         FROM module_artifact_data_snapshot_copy_intents
                         WHERE (status = 'committed' AND committed_at IS NULL)
                            OR (status <> 'committed' AND committed_at IS NOT NULL)
                         LIMIT 1",
                    ))
                    .await?;
                if invalid.is_some() {
                    return Err(DbErr::Migration(
                        "snapshot copy intent lifecycle timestamps are inconsistent".into(),
                    ));
                }
                db.execute_unprepared(
                    "DROP TRIGGER IF EXISTS module_artifact_data_snapshot_copy_source_update_guard;
                     CREATE TRIGGER module_artifact_data_snapshot_copy_intent_insert_guard
                       BEFORE INSERT ON module_artifact_data_snapshot_copy_intents
                       WHEN NEW.status <> 'intent' OR NEW.committed_at IS NOT NULL
                       BEGIN SELECT RAISE(ABORT, 'Snapshot copy intent must begin in intent state'); END;
                     CREATE TRIGGER module_artifact_data_snapshot_copy_intent_duplicate_guard
                       BEFORE INSERT ON module_artifact_data_snapshot_copy_intents
                       WHEN EXISTS (
                         SELECT 1 FROM module_artifact_data_snapshot_copy_intents copy_intent
                          WHERE copy_intent.intent_id = NEW.intent_id
                             OR (copy_intent.tenant_id = NEW.tenant_id
                                 AND copy_intent.data_owner_id = NEW.data_owner_id
                                 AND copy_intent.namespace_instance_id = NEW.namespace_instance_id
                                 AND copy_intent.operation_id = NEW.operation_id
                                 AND copy_intent.operation_kind = NEW.operation_kind
                                 AND copy_intent.object_name = NEW.object_name)
                       )
                       BEGIN SELECT RAISE(IGNORE); END;
                     CREATE TRIGGER module_artifact_data_snapshot_copy_intent_update_guard
                       BEFORE UPDATE ON module_artifact_data_snapshot_copy_intents
                       WHEN NEW.intent_id IS NOT OLD.intent_id
                         OR NEW.tenant_id IS NOT OLD.tenant_id
                         OR NEW.data_owner_id IS NOT OLD.data_owner_id
                         OR NEW.namespace_instance_id IS NOT OLD.namespace_instance_id
                         OR NEW.source_namespace_instance_id IS NOT OLD.source_namespace_instance_id
                         OR NEW.snapshot_id IS NOT OLD.snapshot_id
                         OR NEW.operation_id IS NOT OLD.operation_id
                         OR NEW.operation_request_digest IS NOT OLD.operation_request_digest
                         OR NEW.request_digest IS NOT OLD.request_digest
                         OR NEW.operation_kind IS NOT OLD.operation_kind
                         OR NEW.object_name IS NOT OLD.object_name
                         OR NEW.source_storage_key IS NOT OLD.source_storage_key
                         OR NEW.target_storage_key IS NOT OLD.target_storage_key
                         OR NEW.digest_sha256 IS NOT OLD.digest_sha256
                         OR NEW.size_bytes IS NOT OLD.size_bytes
                         OR NEW.created_at IS NOT OLD.created_at
                         OR NOT (
                           (OLD.status = 'intent' AND NEW.status IN ('intent', 'staging'))
                           OR (OLD.status = 'staging' AND NEW.status IN ('staging', 'committed'))
                           OR (OLD.status = 'committed' AND NEW.status = 'committed')
                         )
                         OR (NEW.status = 'committed' AND NEW.committed_at IS NULL)
                         OR (NEW.status <> 'committed' AND NEW.committed_at IS NOT NULL)
                         OR NOT (
                           NEW.committed_at IS OLD.committed_at
                           OR (OLD.committed_at IS NULL
                               AND NEW.status = 'committed'
                               AND NEW.committed_at IS NOT NULL)
                         )
                       BEGIN SELECT RAISE(ABORT, 'Snapshot copy intent identity/lifecycle is immutable'); END;
                     CREATE TRIGGER module_artifact_data_snapshot_copy_intent_delete_guard
                       BEFORE DELETE ON module_artifact_data_snapshot_copy_intents
                       BEGIN SELECT RAISE(ABORT, 'Snapshot copy intent identity is permanent'); END"
                ).await?;
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "snapshot copy intent identity history cannot be made mutable safely".into(),
        ))
    }
}
