//! Serialize data-object delete claims with namespace retention-hold admission.
use sea_orm::{ConnectionTrait, Statement};
use sea_orm_migration::prelude::*;

use crate::backend::SupportedBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

// Both writers use the same namespace fence. A hold protects the entire
// namespace for object GC, and even an elapsed row protects until reaped.
const POSTGRES: &str = r#"
CREATE INDEX idx_module_data_retention_namespace
  ON module_retention_holds ((target #>> '{identity,namespace_instance_id}'))
  WHERE target->>'target_type' = 'ArtifactDataObject';
CREATE INDEX idx_module_data_gc_deleting_namespace
  ON module_artifact_data_object_gc_candidates (namespace_instance_id)
  WHERE state = 'deleting';
CREATE FUNCTION module_data_object_retention_gate(owner_schema text, namespace uuid)
RETURNS void LANGUAGE plpgsql VOLATILE SET search_path = pg_catalog, pg_temp AS $$
BEGIN
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'Data-object retention admission requires read committed' USING ERRCODE = '25001';
    END IF;
    IF NOT pg_try_advisory_xact_lock(hashtextextended(
        'rustok:data-object-retention-gc:' || owner_schema || ':' || namespace::text, 0
    )) THEN
        RAISE EXCEPTION 'Data-object retention admission fence busy' USING ERRCODE = '55P03';
    END IF;
END $$;
CREATE FUNCTION module_data_object_hold_guard() RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, pg_temp SET row_security = off AS $$
DECLARE
    namespace_text text;
    namespace uuid;
    conflicts boolean;
BEGIN
    IF TG_TABLE_NAME <> 'module_retention_holds' THEN
        RAISE EXCEPTION 'Data-object hold guard attached to an unexpected relation';
    END IF;
    IF NEW.target->>'target_type' IS DISTINCT FROM 'ArtifactDataObject' THEN
        RETURN NEW;
    END IF;
    namespace_text := NEW.target #>> '{identity,namespace_instance_id}';
    namespace := namespace_text::uuid;
    IF namespace IS NULL OR namespace = '00000000-0000-0000-0000-000000000000'
       OR namespace::text <> namespace_text THEN
        RAISE EXCEPTION 'Data-object retention hold requires a canonical namespace' USING ERRCODE = '23514';
    END IF;
    EXECUTE format('SELECT %I.module_data_object_retention_gate($1, $2)', TG_TABLE_SCHEMA)
        USING TG_TABLE_SCHEMA::text, namespace;
    -- The hold carries a namespace, not tenant authority. This definer
    -- function checks only existence across candidate tenant policies.
    EXECUTE format(
        'SELECT EXISTS (SELECT 1 FROM %I.module_artifact_data_object_gc_candidates
         WHERE state = ''deleting'' AND namespace_instance_id = $1)', TG_TABLE_SCHEMA
    ) INTO conflicts USING namespace;
    IF conflicts THEN
        RAISE EXCEPTION 'Data-object retention hold conflicts with a durable delete claim' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_data_object_hold_gc_guard
BEFORE INSERT OR UPDATE ON module_retention_holds
FOR EACH ROW EXECUTE FUNCTION module_data_object_hold_guard();
REVOKE ALL ON FUNCTION module_data_object_hold_guard() FROM PUBLIC;
CREATE FUNCTION module_data_object_gc_hold_guard() RETURNS trigger
LANGUAGE plpgsql VOLATILE SET search_path = pg_catalog, pg_temp SET row_security = off AS $$
DECLARE
    conflicts boolean;
BEGIN
    IF TG_OP = 'UPDATE' THEN
        IF OLD.state = 'deleting' AND (
            NEW.state <> 'deleting'
            OR ROW(NEW.candidate_id, NEW.tenant_id, NEW.data_owner_id,
                   NEW.namespace_instance_id, NEW.storage_key, NEW.policy_revision)
               IS DISTINCT FROM
               ROW(OLD.candidate_id, OLD.tenant_id, OLD.data_owner_id,
                   OLD.namespace_instance_id, OLD.storage_key, OLD.policy_revision)
        ) THEN
            RAISE EXCEPTION 'Data-object delete claim identity is immutable' USING ERRCODE = '23514';
        END IF;
    END IF;
    IF NEW.state <> 'deleting' THEN
        RETURN NEW;
    END IF;
    IF NEW.namespace_instance_id = '00000000-0000-0000-0000-000000000000' THEN
        RAISE EXCEPTION 'Data-object delete claim requires a non-nil namespace' USING ERRCODE = '23514';
    END IF;
    EXECUTE format('SELECT %I.module_data_object_retention_gate($1, $2)', TG_TABLE_SCHEMA)
        USING TG_TABLE_SCHEMA::text, NEW.namespace_instance_id;
    EXECUTE format(
        'SELECT EXISTS (SELECT 1 FROM %I.module_retention_holds
         WHERE target->>''target_type'' = ''ArtifactDataObject''
         AND target #>> ''{identity,namespace_instance_id}'' = $1)', TG_TABLE_SCHEMA
    ) INTO conflicts USING NEW.namespace_instance_id::text;
    IF conflicts THEN
        RAISE EXCEPTION 'Data-object delete claim conflicts with a persisted retention hold' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER module_data_object_gc_hold_guard
BEFORE INSERT OR UPDATE ON module_artifact_data_object_gc_candidates
FOR EACH ROW EXECUTE FUNCTION module_data_object_gc_hold_guard();
"#;

fn sqlite_normalized_namespace(column: &str) -> String {
    format!(
        "CASE WHEN typeof({column}) = 'blob' THEN lower(hex({column})) \
         ELSE replace(lower({column}), '-', '') END"
    )
}

fn sqlite_invalid_namespace(normalized: &str) -> String {
    format!(
        "COALESCE(length({normalized}) <> 32 OR {normalized} GLOB '*[^0-9a-f]*' \
         OR {normalized} = '00000000000000000000000000000000', 1)"
    )
}

// SQLite serializes writers, including trigger execution. Normalize TEXT
// and BLOB UUID storage for historical candidate rows.
fn sqlite_triggers() -> String {
    let candidate = sqlite_normalized_namespace("namespace_instance_id");
    let new_candidate = sqlite_normalized_namespace("NEW.namespace_instance_id");
    let hold = "replace(lower(json_extract(target, '$.identity.namespace_instance_id')), '-', '')";
    let new_hold =
        "replace(lower(json_extract(NEW.target, '$.identity.namespace_instance_id')), '-', '')";
    let invalid_hold = sqlite_invalid_namespace(new_hold);
    let invalid_candidate = sqlite_invalid_namespace(&new_candidate);
    let mut sql = format!(
        "CREATE INDEX idx_module_data_retention_namespace ON module_retention_holds ({hold})
           WHERE json_extract(target, '$.target_type') = 'ArtifactDataObject';
         CREATE INDEX idx_module_data_gc_deleting_namespace ON module_artifact_data_object_gc_candidates (({candidate}))
           WHERE state = 'deleting';
         CREATE TRIGGER module_data_object_gc_claim_identity
         BEFORE UPDATE ON module_artifact_data_object_gc_candidates
         WHEN OLD.state = 'deleting' AND (
              NEW.state <> 'deleting'
              OR NEW.candidate_id IS NOT OLD.candidate_id
              OR NEW.tenant_id IS NOT OLD.tenant_id
              OR NEW.data_owner_id IS NOT OLD.data_owner_id
              OR NEW.namespace_instance_id IS NOT OLD.namespace_instance_id
              OR NEW.storage_key IS NOT OLD.storage_key
              OR NEW.policy_revision IS NOT OLD.policy_revision
         )
         BEGIN SELECT RAISE(ABORT, 'Data-object delete claim identity is immutable'); END;"
    );
    for event in ["INSERT", "UPDATE"] {
        let suffix = event.to_lowercase();
        sql.push_str(&format!(
            "CREATE TRIGGER module_data_object_hold_gc_{suffix}
             BEFORE {event} ON module_retention_holds
             WHEN json_extract(NEW.target, '$.target_type') = 'ArtifactDataObject'
             BEGIN
               SELECT RAISE(ABORT, 'Data-object retention hold requires a valid namespace')
                 WHERE {invalid_hold};
               SELECT RAISE(ABORT, 'Data-object retention hold conflicts with a durable delete claim')
                 WHERE EXISTS (SELECT 1 FROM module_artifact_data_object_gc_candidates
                               WHERE state = 'deleting' AND ({candidate}) = {new_hold});
             END;
             CREATE TRIGGER module_data_object_gc_hold_{suffix}
             BEFORE {event} ON module_artifact_data_object_gc_candidates
             WHEN NEW.state = 'deleting'
             BEGIN
               SELECT RAISE(ABORT, 'Data-object delete claim requires a valid namespace')
                 WHERE {invalid_candidate};
               SELECT RAISE(ABORT, 'Data-object delete claim conflicts with a persisted retention hold')
                 WHERE EXISTS (SELECT 1 FROM module_retention_holds
                               WHERE json_extract(target, '$.target_type') = 'ArtifactDataObject'
                                 AND {hold} = ({new_candidate}));
             END;"
        ));
    }
    sql
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = SupportedBackend::new(manager.get_database_backend())?;
        let preflight = match backend {
            SupportedBackend::Postgres => {
                db.execute_unprepared(
                    "LOCK TABLE module_retention_holds, module_artifact_data_object_gc_candidates
                       IN SHARE ROW EXCLUSIVE MODE NOWAIT;
                     DO $$ BEGIN
                        IF row_security_active('module_retention_holds'::regclass)
                           OR row_security_active('module_artifact_data_object_gc_candidates'::regclass) THEN
                            RAISE EXCEPTION 'Data-object retention cutover requires complete visibility';
                        END IF;
                     END $$;",
                )
                .await?;
                db.execute_unprepared(POSTGRES).await?;
                "SELECT 1 FROM module_retention_holds h
                 WHERE h.target->>'target_type' = 'ArtifactDataObject'
                   AND (h.target #>> '{identity,namespace_instance_id}' IS NULL
                     OR (h.target #>> '{identity,namespace_instance_id}')::uuid::text
                        <> h.target #>> '{identity,namespace_instance_id}'
                     OR h.target #>> '{identity,namespace_instance_id}' = '00000000-0000-0000-0000-000000000000'
                     OR EXISTS (SELECT 1 FROM module_artifact_data_object_gc_candidates c
                                WHERE c.state = 'deleting'
                                  AND c.namespace_instance_id = (h.target #>> '{identity,namespace_instance_id}')::uuid))
                 UNION ALL SELECT 1 FROM module_artifact_data_object_gc_candidates c
                 WHERE c.state = 'deleting' AND c.namespace_instance_id = '00000000-0000-0000-0000-000000000000'
                 LIMIT 1".to_string()
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(&sqlite_triggers()).await?;
                let namespace = "replace(lower(json_extract(h.target, '$.identity.namespace_instance_id')), '-', '')";
                let invalid = sqlite_invalid_namespace(namespace);
                let candidate = sqlite_normalized_namespace("c.namespace_instance_id");
                let invalid_candidate = sqlite_invalid_namespace(&candidate);
                format!(
                    "SELECT 1 FROM module_retention_holds h
                     WHERE json_extract(h.target, '$.target_type') = 'ArtifactDataObject'
                       AND (({invalid}) OR EXISTS (
                          SELECT 1 FROM module_artifact_data_object_gc_candidates c
                          WHERE c.state = 'deleting' AND ({candidate}) = {namespace}
                       ))
                     UNION ALL SELECT 1 FROM module_artifact_data_object_gc_candidates c
                     WHERE c.state = 'deleting' AND ({invalid_candidate})
                     LIMIT 1"
                )
            }
        };
        if db
            .query_one_raw(Statement::from_string(backend.db_backend(), preflight))
            .await?
            .is_some()
        {
            return Err(DbErr::Migration(
                "Data-object hold has an invalid namespace or conflicts with a durable delete claim; offline reconciliation required".into(),
            ));
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "Data-object retention admission fencing cannot be removed safely".into(),
        ))
    }
}
