//! Exact, independently authorized logical absence of unreferenced direct
//! write reservations. This is not an external delete or a second key ledger.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

use super::m20261212_000310_abandoned_restore_keys::ELIGIBLE as RESTORE_ELIGIBLE;

#[derive(DeriveMigrationName)]
pub struct Migration;

// Global physical keys cannot have competing references, even under another
// tenant. Only actual persisted key-reference relations are checked here.
const REFERENCES: &[(&str, &[&str])] = &[
    ("module_artifact_data_objects", &["storage_key"]),
    ("module_artifact_data_object_operations", &["storage_key"]),
    (
        "module_artifact_data_object_upload_chunks",
        &["storage_key"],
    ),
    (
        "module_artifact_data_object_gc_candidates",
        &["storage_key"],
    ),
    (
        "module_artifact_data_snapshot_objects",
        &["source_storage_key", "snapshot_storage_key"],
    ),
    (
        "module_artifact_data_snapshot_copy_intents",
        &["source_storage_key", "target_storage_key"],
    ),
    (
        "module_artifact_data_object_copy_operations",
        &["source_storage_key", "target_storage_key"],
    ),
    (
        "module_artifact_data_restore_delete_effects",
        &["storage_key"],
    ),
    (
        "module_artifact_data_restore_version_attempts",
        &["storage_key"],
    ),
];

pub(crate) fn direct_key_unreferenced_sql(alias: &str) -> String {
    REFERENCES
        .iter()
        .map(|(table, columns)| {
            let matches = columns
                .iter()
                .map(|column| format!("r.{column}={alias}.storage_key"))
                .collect::<Vec<_>>()
                .join(" OR ");
            format!("NOT EXISTS (SELECT 1 FROM {table} r WHERE {matches})")
        })
        .collect::<Vec<_>>()
        .join(" AND ")
}

/// Relation references retain AccessShareLocks so policy DDL cannot change
/// visibility behind the enclosing transaction's evidence and mutation.
pub(crate) fn complete_visibility_sql() -> String {
    let mut tables = vec![
        "module_artifact_data_physical_keys",
        "module_artifact_data_direct_write_reconciliations",
        "module_artifact_data_namespaces",
    ];
    tables.extend(REFERENCES.iter().map(|(table, _)| *table));
    let predicates = tables
        .iter()
        .map(|table| format!("row_security_active('{table}'::regclass)"))
        .collect::<Vec<_>>()
        .join(" OR ");
    let locks = tables
        .iter()
        .enumerate()
        .map(|(i, table)| format!("(SELECT count(*) FROM {table} WHERE FALSE) locked_{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!("SELECT NOT ({predicates}) AS visible FROM {locks}")
}

fn same_scope(left: &str, right: &str) -> String {
    format!("{left}.storage_key={right}.storage_key AND {left}.tenant_id={right}.tenant_id
        AND {left}.data_owner_id={right}.data_owner_id AND {left}.namespace_instance_id={right}.namespace_instance_id")
}

// SQL-side coarse role/scope check; the owner additionally reconstructs the
// entire canonical date/shard/UUID path and authenticates independent evidence.
fn direct_key_shape(alias: &str) -> String {
    let suffix = format!(
        "'/tenants/' || CAST({alias}.tenant_id AS TEXT) ||
        '/owners/' || CAST({alias}.data_owner_id AS TEXT) ||
        '/instances/' || CAST({alias}.namespace_instance_id AS TEXT) || '/%'"
    );
    format!(
        "({alias}.storage_key LIKE 'module-artifact-data/objects' || {suffix} || '.object'
        OR {alias}.storage_key LIKE 'module-artifact-data/staging' || {suffix} || '.part')"
    )
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = SupportedBackend::new(manager.get_database_backend())?;
        let (id, time, digest) = match backend {
            SupportedBackend::Postgres => (
                "UUID",
                "TIMESTAMPTZ",
                "evidence_digest ~ '^sha256:[0-9a-f]{64}$'",
            ),
            SupportedBackend::Sqlite => (
                "TEXT",
                "TEXT",
                "length(evidence_digest)=71 AND substr(evidence_digest,1,7)='sha256:' AND substr(evidence_digest,8) NOT GLOB '*[^0-9a-f]*'",
            ),
        };
        if backend == SupportedBackend::Postgres {
            db.execute_unprepared(
                "LOCK TABLE module_artifact_data_physical_keys IN ACCESS EXCLUSIVE MODE NOWAIT",
            )
            .await?;
        }
        db.execute_unprepared(&format!(
            "CREATE TABLE module_artifact_data_direct_write_reconciliations (
                storage_key TEXT PRIMARY KEY NOT NULL REFERENCES module_artifact_data_physical_keys(storage_key)
                    CHECK(length(storage_key) BETWEEN 1 AND 512),
                tenant_id {id} NOT NULL, data_owner_id {id} NOT NULL, namespace_instance_id {id} NOT NULL,
                evidence_id {id} NOT NULL UNIQUE, evidence_digest TEXT NOT NULL CHECK ({digest}),
                attestor_id {id} NOT NULL,
                disposition TEXT NOT NULL CHECK(disposition IN ('never_dispatched','terminal_no_further_effects')),
                recorded_at {time} NOT NULL,
                CHECK(CAST(evidence_id AS TEXT)<>'00000000-0000-0000-0000-000000000000'
                  AND CAST(attestor_id AS TEXT)<>'00000000-0000-0000-0000-000000000000')
            )"
        )).await?;
        if backend == SupportedBackend::Postgres {
            db.execute_unprepared("ALTER TABLE module_artifact_data_direct_write_reconciliations ENABLE ROW LEVEL SECURITY;
                CREATE POLICY module_artifact_data_direct_write_reconciliations_scope
                  ON module_artifact_data_direct_write_reconciliations
                  USING (tenant_id::text=current_setting('rustok.tenant_id',true))
                  WITH CHECK (tenant_id::text=current_setting('rustok.tenant_id',true))").await?;
        }

        let insert_ok = format!(
            "NOT EXISTS(SELECT 1 FROM module_artifact_data_direct_write_reconciliations r
             WHERE r.storage_key=NEW.storage_key OR r.evidence_id=NEW.evidence_id)
            AND EXISTS(SELECT 1 FROM module_artifact_data_physical_keys k WHERE {}
               AND k.state='reserved' AND k.retired_at IS NULL AND k.abandoned_at IS NULL
               AND {} AND {})
            AND EXISTS(SELECT 1 FROM module_artifact_data_namespaces n
                WHERE n.tenant_id=NEW.tenant_id AND n.data_owner_id=NEW.data_owner_id
                AND n.namespace_instance_id=NEW.namespace_instance_id)",
            same_scope("k", "NEW"),
            direct_key_shape("k"),
            direct_key_unreferenced_sql("k")
        );
        let direct_eligible = format!(
            "EXISTS(SELECT 1 FROM module_artifact_data_direct_write_reconciliations r
            WHERE {} AND r.recorded_at=NEW.abandoned_at)
            AND {} AND {}",
            same_scope("r", "OLD"),
            direct_key_shape("OLD"),
            direct_key_unreferenced_sql("OLD")
        );
        if backend == SupportedBackend::Postgres {
            let visibility = complete_visibility_sql();
            db.execute_unprepared(&format!(
                "CREATE FUNCTION module_direct_write_reconciliation_guard() RETURNS trigger LANGUAGE plpgsql VOLATILE AS $$ BEGIN
                   IF TG_OP='INSERT' THEN
                     IF ({visibility}) AND ({insert_ok}) THEN RETURN NEW; END IF;
                   END IF;
                   RAISE EXCEPTION 'Direct write reconciliation is immutable or not eligible' USING ERRCODE='23514';
                 END $$;
                 CREATE TRIGGER module_direct_write_reconciliation_guard BEFORE INSERT OR UPDATE OR DELETE
                   ON module_artifact_data_direct_write_reconciliations FOR EACH ROW EXECUTE FUNCTION module_direct_write_reconciliation_guard();
                 CREATE TRIGGER module_direct_write_reconciliation_truncate_guard BEFORE TRUNCATE
                   ON module_artifact_data_direct_write_reconciliations FOR EACH STATEMENT EXECUTE FUNCTION module_direct_write_reconciliation_guard();"
            )).await?;
        } else {
            db.execute_unprepared(&format!(
                "CREATE TRIGGER module_direct_write_reconciliation_insert BEFORE INSERT
                   ON module_artifact_data_direct_write_reconciliations WHEN NOT ({insert_ok})
                   BEGIN SELECT RAISE(ABORT,'Direct write reconciliation is not eligible'); END;
                 CREATE TRIGGER module_direct_write_reconciliation_update BEFORE UPDATE
                   ON module_artifact_data_direct_write_reconciliations
                   BEGIN SELECT RAISE(ABORT,'Direct write reconciliation is immutable'); END;
                 CREATE TRIGGER module_direct_write_reconciliation_delete BEFORE DELETE
                   ON module_artifact_data_direct_write_reconciliations
                   BEGIN SELECT RAISE(ABORT,'Direct write reconciliation is immutable'); END;"
            ))
            .await?;
        }
        let eligible = match backend {
            SupportedBackend::Postgres => format!(
                "CASE WHEN ({RESTORE_ELIGIBLE}) THEN TRUE ELSE (({}) AND ({direct_eligible})) END",
                complete_visibility_sql()
            ),
            SupportedBackend::Sqlite => format!("({RESTORE_ELIGIBLE}) OR ({direct_eligible})"),
        };
        replace_physical_guard(manager, backend, &eligible).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        use sea_orm::{DbBackend, Statement};
        let db = manager.get_connection();
        let backend = SupportedBackend::new(manager.get_database_backend())?;
        if backend == SupportedBackend::Postgres {
            // Same lock order as the writer and up migration. Exclusive
            // locks prevent concurrent receipt insertion or policy change
            // between the global emptiness check and removing the journal.
            db.execute_unprepared(
                "LOCK TABLE module_artifact_data_physical_keys, module_artifact_data_direct_write_reconciliations IN ACCESS EXCLUSIVE MODE NOWAIT"
            ).await?;
            let row = db.query_one_raw(Statement::from_string(DbBackend::Postgres,
                "SELECT NOT row_security_active('module_artifact_data_direct_write_reconciliations'::regclass) AND current_setting('transaction_isolation')='read committed' AS visible"
            )).await?.ok_or_else(|| DbErr::Migration("Direct write rollback visibility is unknown".into()))?;
            if !row.try_get::<bool>("", "visible")? {
                return Err(DbErr::Migration(
                    "Direct write rollback requires current, complete reconciliation visibility"
                        .into(),
                ));
            }
        }
        // The migration runs transactionally. SQLite serializes the write
        // upgrade; a competing committed writer invalidates the read snapshot.
        let row = db.query_one_raw(Statement::from_string(
            backend.db_backend(),
            "SELECT EXISTS (SELECT 1 FROM module_artifact_data_direct_write_reconciliations) AS occupied"
        )).await?.ok_or_else(|| DbErr::Migration("Direct write rollback occupancy is unknown".into()))?;
        if row.try_get::<bool>("", "occupied")? {
            return Err(DbErr::Migration(
                "Direct write reconciliation and abandoned identities cannot be reopened safely"
                    .into(),
            ));
        }
        // Restore the prior guard before removing a relation it references.
        // Never delete or reset physical allocations, including prior restore
        // abandonments. This is reversible only before any direct receipt.
        replace_physical_guard(manager, backend, RESTORE_ELIGIBLE).await?;
        db.execute_unprepared("DROP TABLE module_artifact_data_direct_write_reconciliations")
            .await?;
        if backend == SupportedBackend::Postgres {
            db.execute_unprepared("DROP FUNCTION module_direct_write_reconciliation_guard()")
                .await?;
        }
        Ok(())
    }
}

async fn replace_physical_guard(
    manager: &SchemaManager<'_>,
    backend: SupportedBackend,
    eligible: &str,
) -> Result<(), DbErr> {
    let db = manager.get_connection();
    match backend {
        SupportedBackend::Postgres => {
            db.execute_unprepared(&format!(
                "CREATE OR REPLACE FUNCTION module_artifact_data_physical_key_guard()
                 RETURNS TRIGGER LANGUAGE plpgsql VOLATILE AS $$ BEGIN
                   IF TG_OP='INSERT' THEN
                     IF NEW.state='reserved' AND NEW.retired_at IS NULL AND NEW.abandoned_at IS NULL THEN RETURN NEW; END IF;
                   ELSIF TG_OP='UPDATE' THEN
                     IF ROW(NEW.storage_key,NEW.tenant_id,NEW.data_owner_id,NEW.namespace_instance_id)
                        IS NOT DISTINCT FROM ROW(OLD.storage_key,OLD.tenant_id,OLD.data_owner_id,OLD.namespace_instance_id)
                        AND OLD.abandoned_at IS NULL AND OLD.retired_at IS NULL THEN
                       IF NEW.abandoned_at IS NULL AND (
                           (OLD.state='reserved' AND NEW.state='published' AND NEW.retired_at IS NULL)
                           OR (OLD.state='published' AND NEW.state='published' AND NEW.retired_at IS NOT NULL))
                         THEN RETURN NEW;
                       ELSIF OLD.state='reserved' AND NEW.state='reserved' AND NEW.abandoned_at IS NOT NULL
                         AND NEW.retired_at IS NULL AND current_setting('transaction_isolation')='read committed'
                         AND ({eligible}) THEN RETURN NEW;
                       END IF;
                     END IF;
                   END IF;
                   RAISE EXCEPTION 'Physical object allocation is permanent' USING ERRCODE='23514';
                 END $$"
            )).await?;
        }
        SupportedBackend::Sqlite => {
            db.execute_unprepared(&format!(
                "DROP TRIGGER module_artifact_data_physical_key_update_guard;
                 CREATE TRIGGER module_artifact_data_physical_key_update_guard BEFORE UPDATE ON module_artifact_data_physical_keys
                 WHEN NEW.storage_key IS NOT OLD.storage_key OR NEW.tenant_id IS NOT OLD.tenant_id
                   OR NEW.data_owner_id IS NOT OLD.data_owner_id OR NEW.namespace_instance_id IS NOT OLD.namespace_instance_id
                   OR OLD.abandoned_at IS NOT NULL OR OLD.retired_at IS NOT NULL
                   OR NOT (
                     (NEW.abandoned_at IS NULL AND (
                        (OLD.state='reserved' AND NEW.state='published' AND NEW.retired_at IS NULL)
                        OR (OLD.state='published' AND NEW.state='published' AND NEW.retired_at IS NOT NULL)))
                     OR (OLD.state='reserved' AND NEW.state='reserved' AND NEW.retired_at IS NULL
                        AND NEW.abandoned_at IS NOT NULL AND ({eligible})))
                 BEGIN SELECT RAISE(ABORT,'Physical object allocation is permanent'); END"
            )).await?;
        }
    }
    Ok(())
}
