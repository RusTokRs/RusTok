use sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait};
use sea_orm_migration::prelude::*;

mod consumer_completions;
pub use consumer_completions::{
    OutboxConsumerCompletionsMigration, create_outbox_consumer_completions,
    drop_outbox_consumer_completions,
};

#[derive(DeriveMigrationName)]
pub struct SysEventsMigration;

#[async_trait::async_trait]
impl MigrationTrait for SysEventsMigration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let txn = manager.get_connection().begin().await?;
        let nested = SchemaManager::new(&txn);
        let manager = &nested;
        create_sys_events_schema(manager).await?;
        create_sys_events_claim_index(manager).await?;
        create_sys_events_retention_index(manager).await?;
        add_sys_events_tenant_column(manager).await?;
        create_sys_events_tenant_index(manager).await?;
        add_sys_events_integrity_checks(manager).await?;
        create_owner_operation_receipts_table(manager).await?;
        create_sys_event_consumer_tables(manager).await?;
        create_outbox_temporal_clock(manager).await?;
        create_outbox_execution_policy(manager).await?;
        create_outbox_execution_policy_integrity(manager).await?;
        create_outbox_retry_policy_integrity(manager).await?;
        create_outbox_temporal_clock_integrity(manager).await?;
        create_outbox_dispatch_attempts(manager).await?;
        create_outbox_delivery_checkpoints(manager).await?;
        add_consumer_route_column(manager).await?;
        create_outbox_delivery_history_integrity(manager).await?;
        create_outbox_event_envelope_integrity(manager).await?;
        create_outbox_event_state_integrity(manager).await?;
        create_outbox_event_retention_policy(manager).await?;
        create_outbox_consumer_receipt_integrity(manager).await?;
        create_outbox_owner_receipt_integrity(manager).await?;
        create_outbox_event_identity_authority(manager).await?;
        create_outbox_replay_generation_integrity(manager).await?;
        create_outbox_dlq_replay_audit(manager).await?;
        create_outbox_delete_lock_fence(manager).await?;
        create_outbox_relation_lock_fences(manager).await?;
        create_outbox_policy_relation_lock_fences(manager).await?;
        create_outbox_attempt_settlement_integrity(manager).await?;
        create_outbox_broker_recovery_integrity(manager).await?;
        create_outbox_delivery_time_integrity(manager).await?;
        create_outbox_checkpoint_outcome_integrity(manager).await?;
        create_outbox_attempt_accounting_integrity(manager).await?;
        create_outbox_retry_deadline_integrity(manager).await?;
        create_outbox_primary_attempt_integrity(manager).await?;
        create_outbox_admission_waiters(manager).await?;
        create_outbox_admission_waiter_integrity(manager).await?;
        create_outbox_live_claim_integrity(manager).await?;
        create_outbox_ack_time_integrity(manager).await?;
        create_outbox_replay_audit_time_integrity(manager).await?;
        create_outbox_trigger_schema_fence(manager).await?;
        create_outbox_settlement_lock_fence(manager).await?;
        create_outbox_receipt_and_admission_clock_fence(manager).await?;
        create_outbox_event_clock_fence(manager).await?;
        create_outbox_replay_audit_obligation(manager).await?;
        create_outbox_consumer_positions(manager).await?;
        create_outbox_consumer_completions(manager).await?;
        create_outbox_iggy_cutovers(manager).await?;
        txn.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        drop_outbox_consumer_completions(manager).await?;
        drop_outbox_iggy_cutovers(manager).await?;
        drop_outbox_consumer_positions(manager).await?;
        drop_outbox_replay_audit_obligation(manager).await?;
        drop_outbox_event_clock_fence(manager).await?;
        drop_outbox_receipt_and_admission_clock_fence(manager).await?;
        drop_outbox_settlement_lock_fence(manager).await?;
        drop_outbox_trigger_schema_fence(manager).await?;
        drop_outbox_replay_audit_time_integrity(manager).await?;
        drop_outbox_ack_time_integrity(manager).await?;
        drop_outbox_live_claim_integrity(manager).await?;
        drop_outbox_admission_waiter_integrity(manager).await?;
        drop_outbox_admission_waiters(manager).await?;
        drop_outbox_primary_attempt_integrity(manager).await?;
        drop_outbox_retry_deadline_integrity(manager).await?;
        drop_outbox_attempt_accounting_integrity(manager).await?;
        drop_outbox_checkpoint_outcome_integrity(manager).await?;
        drop_outbox_delivery_time_integrity(manager).await?;
        drop_outbox_attempt_settlement_integrity(manager).await?;
        drop_outbox_policy_relation_lock_fences(manager).await?;
        drop_outbox_relation_lock_fences(manager).await?;
        drop_outbox_delete_lock_fence(manager).await?;
        drop_outbox_dlq_replay_audit(manager).await?;
        drop_outbox_replay_generation_integrity(manager).await?;
        drop_outbox_event_identity_authority(manager).await?;
        drop_outbox_owner_receipt_integrity(manager).await?;
        drop_outbox_event_retention_policy(manager).await?;
        drop_outbox_event_state_integrity(manager).await?;
        drop_outbox_event_envelope_integrity(manager).await?;
        drop_outbox_delivery_history_integrity(manager).await?;
        drop_outbox_delivery_checkpoints(manager).await?;
        drop_outbox_dispatch_attempts(manager).await?;
        drop_outbox_execution_policy(manager).await?;
        drop_outbox_temporal_clock(manager).await?;
        drop_sys_event_consumer_tables(manager).await?;
        drop_owner_operation_receipts_table(manager).await?;
        drop_sys_events_schema(manager).await
    }
}

// PostgreSQL executes BEFORE triggers of the same kind in name order.
// Admit late relation/row locks before any existing eligibility guard or FK
// cascade reads them. Direct DELETE already holds the parent row, so never
// wait for the earlier policy or registry authority in this path.
const POSTGRES_DELETE_LOCK_FENCE: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_delete_locks() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
BEGIN
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'outbox event deletion requires READ COMMITTED' USING ERRCODE = '23514';
    END IF;
    EXECUTE format('LOCK TABLE %I.outbox_event_retention_policy IN ROW SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format('SELECT id FROM %I.outbox_event_retention_policy WHERE id = 1 FOR SHARE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format('LOCK TABLE %I.sys_event_consumers IN SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format('LOCK TABLE %I.outbox_dispatch_attempts, %I.outbox_delivery_checkpoints, %I.sys_event_consumer_receipts IN ROW EXCLUSIVE MODE NOWAIT', TG_TABLE_SCHEMA, TG_TABLE_SCHEMA, TG_TABLE_SCHEMA);
    EXECUTE format('LOCK TABLE %I.outbox_event_identities, %I.outbox_temporal_clock IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA, TG_TABLE_SCHEMA);
    EXECUTE format('SELECT 1 FROM %I.outbox_dispatch_attempts WHERE event_id = $1 FOR UPDATE NOWAIT', TG_TABLE_SCHEMA) USING OLD.id;
    EXECUTE format('SELECT 1 FROM %I.outbox_delivery_checkpoints WHERE event_id = $1 FOR UPDATE NOWAIT', TG_TABLE_SCHEMA) USING OLD.id;
    EXECUTE format('SELECT 1 FROM %I.sys_event_consumer_receipts WHERE outbox_event_id = $1 FOR UPDATE NOWAIT', TG_TABLE_SCHEMA) USING OLD.id;
    RETURN OLD;
END $body$;
"#;

/// Install an additive direct-delete fence without replacing existing state,
/// retention or identity guards. SQLite already serializes database writers.
pub async fn create_outbox_delete_lock_fence(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let db = manager.get_connection();
    match db.get_database_backend() {
        DbBackend::Postgres => {
            let txn = db.begin().await?;
            txn.execute_unprepared("LOCK TABLE sys_events IN ACCESS EXCLUSIVE MODE NOWAIT")
                .await?;
            txn.execute_unprepared(POSTGRES_DELETE_LOCK_FENCE).await?;
            txn.execute_unprepared(
                "DROP TRIGGER IF EXISTS outbox_00_delete_lock_fence ON sys_events",
            )
            .await?;
            txn.execute_unprepared("CREATE TRIGGER outbox_00_delete_lock_fence BEFORE DELETE ON sys_events FOR EACH ROW EXECUTE FUNCTION outbox_guard_delete_locks()").await?;
            txn.commit().await
        }
        DbBackend::Sqlite => Ok(()),
        _ => Err(DbErr::Migration(
            "unsupported outbox delete lock fence backend".into(),
        )),
    }
}

pub async fn drop_outbox_delete_lock_fence(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let db = manager.get_connection();
    match db.get_database_backend() {
        DbBackend::Postgres => {
            let txn = db.begin().await?;
            txn.execute_unprepared("LOCK TABLE sys_events IN ACCESS EXCLUSIVE MODE NOWAIT")
                .await?;
            txn.execute_unprepared(
                "DROP TRIGGER IF EXISTS outbox_00_delete_lock_fence ON sys_events",
            )
            .await?;
            txn.execute_unprepared("DROP FUNCTION IF EXISTS outbox_guard_delete_locks()")
                .await?;
            txn.commit().await
        }
        DbBackend::Sqlite => Ok(()),
        _ => Err(DbErr::Migration(
            "unsupported outbox delete lock fence backend".into(),
        )),
    }
}

#[derive(DeriveMigrationName)]
pub struct OutboxDeleteLockFenceMigration;

#[async_trait::async_trait]
impl MigrationTrait for OutboxDeleteLockFenceMigration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        create_outbox_delete_lock_fence(manager).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        drop_outbox_delete_lock_fence(manager).await
    }
}

// Row NOWAIT in the existing integrity guards does not cover relation
// acquisition. These additive preflight triggers reserve only the relation
// modes used by the later guard/FK, before it can implicitly wait.
const POSTGRES_RELATION_LOCK_FENCES: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_relation_locks() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
BEGIN
    IF TG_TABLE_NAME = 'sys_events' THEN
        -- Runs before the existing AFTER INSERT identity reservation.
        EXECUTE format('LOCK TABLE %I.outbox_event_identities IN ROW EXCLUSIVE MODE NOWAIT', TG_TABLE_SCHEMA);
    ELSIF TG_TABLE_NAME = 'sys_event_consumers' THEN
        -- The retirement guard already reserves sys_events in SHARE mode.
        EXECUTE format('LOCK TABLE %I.sys_events IN SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
        EXECUTE format('LOCK TABLE %I.sys_event_consumer_receipts IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
    ELSIF TG_TABLE_NAME IN ('outbox_dispatch_attempts', 'outbox_delivery_checkpoints', 'sys_event_consumer_receipts', 'outbox_event_identities') THEN
        IF TG_OP = 'DELETE' THEN
            -- Existing deletion guards only inspect the source.
            EXECUTE format('LOCK TABLE %I.sys_events IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
        ELSE
            IF TG_TABLE_NAME = 'sys_event_consumer_receipts' THEN
                EXECUTE format('LOCK TABLE %I.sys_event_consumers IN SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
            END IF;
            EXECUTE format('LOCK TABLE %I.sys_events IN ROW SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
            IF TG_TABLE_NAME = 'outbox_dispatch_attempts' AND TG_OP = 'INSERT' THEN
                EXECUTE format('LOCK TABLE %I.outbox_delivery_checkpoints IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
            ELSIF TG_TABLE_NAME = 'outbox_delivery_checkpoints' AND TG_OP = 'UPDATE' THEN
                EXECUTE format('LOCK TABLE %I.outbox_dispatch_attempts IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
            END IF;
        END IF;
    ELSE
        RAISE EXCEPTION 'unsupported outbox relation lock fence' USING ERRCODE = '23514';
    END IF;
    IF TG_OP = 'DELETE' THEN
        RETURN OLD;
    END IF;
    RETURN NEW;
END $body$;
"#;

// Name order precedes every existing guard on the same trigger event.
const OUTBOX_RELATION_LOCK_TRIGGERS: &[(&str, &str)] = &[
    ("sys_events", "AFTER INSERT"),
    ("sys_event_consumers", "BEFORE DELETE"),
    (
        "outbox_dispatch_attempts",
        "BEFORE INSERT OR UPDATE OR DELETE",
    ),
    (
        "outbox_delivery_checkpoints",
        "BEFORE INSERT OR UPDATE OR DELETE",
    ),
    ("sys_event_consumer_receipts", "BEFORE INSERT OR DELETE"),
    ("outbox_event_identities", "BEFORE INSERT"),
];

async fn set_outbox_relation_lock_fences(
    manager: &SchemaManager<'_>,
    install: bool,
) -> Result<(), DbErr> {
    let db = manager.get_connection();
    match db.get_database_backend() {
        DbBackend::Postgres => {
            let txn = db.begin().await?;
            txn.execute_unprepared(
                "LOCK TABLE sys_event_consumers, sys_events, outbox_dispatch_attempts, outbox_delivery_checkpoints, sys_event_consumer_receipts, outbox_event_identities IN ACCESS EXCLUSIVE MODE NOWAIT",
            ).await?;
            if install {
                txn.execute_unprepared(POSTGRES_RELATION_LOCK_FENCES)
                    .await?;
            }
            for (table, timing) in OUTBOX_RELATION_LOCK_TRIGGERS {
                txn.execute_unprepared(&format!(
                    "DROP TRIGGER IF EXISTS outbox_00_relation_lock_fence ON {table}"
                ))
                .await?;
                if install {
                    txn.execute_unprepared(&format!(
                        "CREATE TRIGGER outbox_00_relation_lock_fence {timing} ON {table} FOR EACH ROW EXECUTE FUNCTION outbox_guard_relation_locks()"
                    )).await?;
                }
            }
            if !install {
                txn.execute_unprepared("DROP FUNCTION IF EXISTS outbox_guard_relation_locks()")
                    .await?;
            }
            txn.commit().await
        }
        DbBackend::Sqlite => Ok(()),
        _ => Err(DbErr::Migration(
            "unsupported outbox relation lock fence backend".into(),
        )),
    }
}

pub async fn create_outbox_relation_lock_fences(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    set_outbox_relation_lock_fences(manager, true).await
}

pub async fn drop_outbox_relation_lock_fences(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    set_outbox_relation_lock_fences(manager, false).await
}

const POSTGRES_PRIMARY_ATTEMPT_GUARDS: &str = r#"
CREATE OR REPLACE FUNCTION outbox_capture_primary_attempt() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE source_attempt uuid; recorded uuid;
BEGIN
    EXECUTE format('LOCK TABLE %I.outbox_primary_attempts IN ROW EXCLUSIVE MODE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format('SELECT a.id FROM %I.outbox_dispatch_attempts a JOIN %I.sys_events e ON e.id = a.event_id WHERE a.event_id = $1 AND a.state = ''open'' AND a.claim_token = e.claimed_by', TG_TABLE_SCHEMA, TG_TABLE_SCHEMA)
        INTO source_attempt USING NEW.event_id;
    IF source_attempt IS NULL THEN
        RAISE EXCEPTION 'outbox primary confirmation lacks exact current intent' USING ERRCODE = '23514';
    END IF;
    EXECUTE format('INSERT INTO %I.outbox_primary_attempts (event_id, attempt_id, legacy_inferred) VALUES ($1, $2, false)', TG_TABLE_SCHEMA)
        USING NEW.event_id, source_attempt;
    EXECUTE format('SELECT attempt_id FROM %I.outbox_primary_attempts WHERE event_id = $1 AND NOT legacy_inferred', TG_TABLE_SCHEMA)
        INTO recorded USING NEW.event_id;
    IF recorded IS DISTINCT FROM source_attempt THEN
        RAISE EXCEPTION 'outbox primary attempt capture mismatch' USING ERRCODE = '23514';
    END IF;
    RETURN NULL;
END $body$;

CREATE OR REPLACE FUNCTION outbox_guard_primary_attempt_record() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE allowed boolean;
BEGIN
    IF TG_OP IN ('UPDATE', 'TRUNCATE') THEN
        RAISE EXCEPTION 'outbox primary attempt identity is immutable' USING ERRCODE = '23514';
    END IF;
    IF TG_OP = 'DELETE' THEN
        EXECUTE format('LOCK TABLE %I.sys_events IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
        EXECUTE format('SELECT EXISTS (SELECT 1 FROM %I.sys_events WHERE id = $1)', TG_TABLE_SCHEMA)
            INTO allowed USING OLD.event_id;
        IF allowed THEN
            RAISE EXCEPTION 'outbox primary attempt follows event retention' USING ERRCODE = '23514';
        END IF;
        RETURN OLD;
    END IF;
    IF NEW.legacy_inferred OR current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'invalid outbox primary attempt admission' USING ERRCODE = '23514';
    END IF;
    EXECUTE format('LOCK TABLE %I.sys_events IN ROW SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format('LOCK TABLE %I.outbox_dispatch_attempts IN ROW SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format('LOCK TABLE %I.outbox_delivery_checkpoints IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format('SELECT e.id FROM %I.sys_events e WHERE e.id = $1 FOR UPDATE NOWAIT', TG_TABLE_SCHEMA) USING NEW.event_id;
    EXECUTE format('SELECT EXISTS (SELECT 1 FROM %I.sys_events e JOIN %I.outbox_dispatch_attempts a ON a.event_id = e.id JOIN %I.outbox_delivery_checkpoints c ON c.event_id = e.id WHERE e.id = $1 AND e.status = ''pending'' AND e.claimed_at IS NOT NULL AND a.id = $2 AND a.state = ''open'' AND a.claim_token = e.claimed_by AND c.primary_confirmed_at >= a.started_at)', TG_TABLE_SCHEMA, TG_TABLE_SCHEMA, TG_TABLE_SCHEMA)
        INTO allowed USING NEW.event_id, NEW.attempt_id;
    IF NOT allowed THEN
        RAISE EXCEPTION 'outbox primary attempt requires confirmed current intent' USING ERRCODE = '23514';
    END IF;
    -- The composite FK will acquire a key-share lock. Reserve that exact
    -- child row NOWAIT so a direct checkpoint writer cannot wait late.
    EXECUTE format('SELECT 1 FROM %I.outbox_dispatch_attempts WHERE event_id = $1 AND id = $2 FOR KEY SHARE NOWAIT', TG_TABLE_SCHEMA) USING NEW.event_id, NEW.attempt_id;
    RETURN NEW;
END $body$;

CREATE OR REPLACE FUNCTION outbox_guard_exact_primary_outcome() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE invalid boolean;
BEGIN
    EXECUTE format('LOCK TABLE %I.outbox_primary_attempts, %I.outbox_delivery_checkpoints IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA, TG_TABLE_SCHEMA);
    EXECUTE format('SELECT EXISTS (SELECT 1 FROM %I.outbox_primary_attempts p JOIN %I.outbox_delivery_checkpoints c ON c.event_id = p.event_id WHERE p.event_id = $1 AND p.attempt_id = $2 AND ($3 = ''not_started'' OR c.primary_confirmed_at IS NULL OR c.primary_confirmed_at < $4 OR c.primary_confirmed_at > $5))', TG_TABLE_SCHEMA, TG_TABLE_SCHEMA)
        INTO invalid USING OLD.event_id, OLD.id, NEW.state, OLD.started_at, NEW.finished_at;
    IF invalid THEN
        RAISE EXCEPTION 'outbox attempt closure would invalidate primary confirmation evidence (exact identity)' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $body$;

CREATE OR REPLACE FUNCTION outbox_guard_exact_primary_recovery() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE invalid boolean;
BEGIN
    EXECUTE format('LOCK TABLE %I.outbox_dispatch_attempts, %I.outbox_primary_attempts IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA, TG_TABLE_SCHEMA);
    EXECUTE format('SELECT EXISTS (SELECT 1 FROM %I.outbox_dispatch_attempts a WHERE a.event_id = $1 AND a.state = ''open'' AND a.claim_token IS DISTINCT FROM $2 AND NOT EXISTS (SELECT 1 FROM %I.outbox_primary_attempts p WHERE p.event_id = a.event_id AND p.attempt_id = a.id AND NOT p.legacy_inferred))', TG_TABLE_SCHEMA, TG_TABLE_SCHEMA)
        INTO invalid USING OLD.id, OLD.claimed_by;
    IF invalid THEN
        RAISE EXCEPTION 'outbox recovered dispatch requires exact non-inferred primary attempt' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $body$;

CREATE OR REPLACE FUNCTION outbox_guard_primary_attempt_delete_locks() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
BEGIN
    EXECUTE format('LOCK TABLE %I.outbox_primary_attempts IN ROW EXCLUSIVE MODE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format('SELECT 1 FROM %I.outbox_primary_attempts WHERE event_id = $1 FOR UPDATE NOWAIT', TG_TABLE_SCHEMA) USING OLD.id;
    RETURN OLD;
END $body$;
"#;

const SQLITE_PRIMARY_ATTEMPT_GUARDS: &str = r#"
CREATE TRIGGER outbox_capture_primary_attempt AFTER UPDATE ON outbox_delivery_checkpoints
WHEN OLD.primary_confirmed_at IS NULL AND NEW.primary_confirmed_at IS NOT NULL
BEGIN
    INSERT INTO outbox_primary_attempts (event_id, attempt_id, legacy_inferred)
    SELECT a.event_id, a.id, 0 FROM outbox_dispatch_attempts a JOIN sys_events e ON e.id = a.event_id
    WHERE a.event_id = NEW.event_id AND a.state = 'open' AND a.claim_token = e.claimed_by;
    SELECT CASE WHEN NOT EXISTS (
        SELECT 1 FROM outbox_primary_attempts p JOIN outbox_dispatch_attempts a ON a.id = p.attempt_id
        JOIN sys_events e ON e.id = a.event_id
        WHERE p.event_id = NEW.event_id AND a.event_id = p.event_id AND p.legacy_inferred = 0
          AND a.state = 'open' AND a.claim_token = e.claimed_by
    ) THEN RAISE(ABORT, 'outbox primary attempt capture mismatch') END;
END;

CREATE TRIGGER outbox_primary_attempt_insert_guard BEFORE INSERT ON outbox_primary_attempts
WHEN NEW.legacy_inferred IS NOT 0
 OR EXISTS (SELECT 1 FROM outbox_primary_attempts WHERE event_id = NEW.event_id OR attempt_id = NEW.attempt_id)
 OR NOT EXISTS (SELECT 1 FROM sys_events e JOIN outbox_dispatch_attempts a ON a.event_id = e.id
    JOIN outbox_delivery_checkpoints c ON c.event_id = e.id
    WHERE e.id = NEW.event_id AND e.status = 'pending' AND e.claimed_at IS NOT NULL
      AND a.id = NEW.attempt_id AND a.state = 'open' AND a.claim_token = e.claimed_by
      AND julianday(c.primary_confirmed_at) >= julianday(a.started_at))
BEGIN SELECT RAISE(ABORT, 'outbox primary attempt requires confirmed current intent'); END;

CREATE TRIGGER outbox_primary_attempt_update_guard BEFORE UPDATE ON outbox_primary_attempts
BEGIN SELECT RAISE(ABORT, 'outbox primary attempt identity is immutable'); END;

CREATE TRIGGER outbox_primary_attempt_delete_guard BEFORE DELETE ON outbox_primary_attempts
WHEN EXISTS (SELECT 1 FROM sys_events WHERE id = OLD.event_id)
BEGIN SELECT RAISE(ABORT, 'outbox primary attempt follows event retention'); END;

CREATE TRIGGER outbox_exact_primary_outcome_guard BEFORE UPDATE ON outbox_dispatch_attempts
WHEN OLD.state = 'open' AND NEW.state <> 'open'
 AND EXISTS (SELECT 1 FROM outbox_primary_attempts p JOIN outbox_delivery_checkpoints c ON c.event_id = p.event_id
    WHERE p.event_id = OLD.event_id AND p.attempt_id = OLD.id
      AND (NEW.state = 'not_started' OR julianday(c.primary_confirmed_at) IS NULL
           OR julianday(NEW.finished_at) IS NULL OR julianday(OLD.started_at) IS NULL
           OR julianday(c.primary_confirmed_at) < julianday(OLD.started_at)
           OR julianday(c.primary_confirmed_at) > julianday(NEW.finished_at)))
BEGIN SELECT RAISE(ABORT, 'outbox attempt closure would invalidate primary confirmation evidence (exact identity)'); END;

CREATE TRIGGER outbox_exact_primary_recovery_guard BEFORE UPDATE ON sys_events
WHEN OLD.status = 'pending' AND NEW.status = 'dispatched' AND OLD.claimed_by IS NOT NULL
 AND EXISTS (SELECT 1 FROM outbox_dispatch_attempts a WHERE a.event_id = OLD.id AND a.state = 'open'
    AND a.claim_token IS NOT OLD.claimed_by
    AND NOT EXISTS (SELECT 1 FROM outbox_primary_attempts p WHERE p.event_id = a.event_id
        AND p.attempt_id = a.id AND p.legacy_inferred = 0))
BEGIN SELECT RAISE(ABORT, 'outbox recovered dispatch requires exact non-inferred primary attempt'); END;
"#;

/// New receipts bind their exact current intent at confirmation time.
/// Historical unique interval matches are marked inferred, never eligible
/// for broker-only recovery of an interrupted attempt. Ambiguity is not repaired.
async fn set_outbox_primary_attempt_integrity(
    manager: &SchemaManager<'_>,
    install: bool,
) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let nested = SchemaManager::new(&txn);
    let backend = txn.get_database_backend();
    let exists = nested.has_table("outbox_primary_attempts").await?;
    match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared("LOCK TABLE sys_events, outbox_dispatch_attempts, outbox_delivery_checkpoints IN ACCESS EXCLUSIVE MODE NOWAIT").await?;
            if exists {
                txn.execute_unprepared(
                    "LOCK TABLE outbox_primary_attempts IN ACCESS EXCLUSIVE MODE NOWAIT",
                )
                .await?;
            }
        }
        DbBackend::Sqlite => {
            txn.execute_unprepared("UPDATE sys_events SET retry_count = retry_count WHERE 1 = 0")
                .await?;
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox primary attempt backend".into(),
            ));
        }
    }
    if install {
        txn.execute_unprepared("CREATE UNIQUE INDEX IF NOT EXISTS uq_outbox_primary_attempt_identity ON outbox_dispatch_attempts (event_id, id)").await?;
        let without_rowid = if backend == DbBackend::Sqlite {
            " WITHOUT ROWID"
        } else {
            ""
        };
        txn.execute_unprepared(&format!(
            "CREATE TABLE IF NOT EXISTS outbox_primary_attempts (
                event_id UUID NOT NULL PRIMARY KEY,
                attempt_id UUID NOT NULL UNIQUE,
                legacy_inferred BOOLEAN NOT NULL CHECK (legacy_inferred IN (false, true)),
                FOREIGN KEY (event_id, attempt_id) REFERENCES outbox_dispatch_attempts (event_id, id) ON DELETE CASCADE
            ){without_rowid}"
        )).await?;
        let coverage = match backend {
            DbBackend::Postgres => {
                "a.started_at <= c.primary_confirmed_at AND (a.finished_at IS NULL OR a.finished_at >= c.primary_confirmed_at)"
            }
            DbBackend::Sqlite => {
                "julianday(a.started_at) <= julianday(c.primary_confirmed_at) AND (a.finished_at IS NULL OR julianday(a.finished_at) >= julianday(c.primary_confirmed_at))"
            }
            _ => unreachable!(),
        };
        let candidates = format!(
            "a.event_id = c.event_id AND a.state IN ('open', 'confirmed', 'uncertain') AND {coverage}"
        );
        if !exists {
            let ambiguous = format!(
                "SELECT COUNT(*) AS count FROM outbox_delivery_checkpoints c WHERE c.primary_confirmed_at IS NOT NULL AND (SELECT COUNT(*) FROM outbox_dispatch_attempts a WHERE {candidates}) <> 1"
            );
            let row = txn
                .query_one_raw(Statement::from_string(backend, ambiguous))
                .await?
                .ok_or_else(|| {
                    DbErr::Migration("outbox legacy checkpoint attribution unavailable".into())
                })?;
            if row.try_get::<i64>("", "count")? != 0 {
                return Err(DbErr::Migration("outbox legacy checkpoint has ambiguous or absent attempt identity; offline reconciliation required".into()));
            }
            txn.execute_unprepared(&format!("INSERT INTO outbox_primary_attempts (event_id, attempt_id, legacy_inferred) SELECT c.event_id, a.id, true FROM outbox_delivery_checkpoints c JOIN outbox_dispatch_attempts a ON {candidates} WHERE c.primary_confirmed_at IS NOT NULL")).await?;
        }
        let invalid = format!(
            "SELECT COUNT(*) AS count FROM outbox_delivery_checkpoints c LEFT JOIN outbox_primary_attempts p ON p.event_id = c.event_id WHERE (c.primary_confirmed_at IS NULL AND p.event_id IS NOT NULL) OR (c.primary_confirmed_at IS NOT NULL AND (p.event_id IS NULL OR NOT EXISTS (SELECT 1 FROM outbox_dispatch_attempts a WHERE a.id = p.attempt_id AND {candidates})))"
        );
        let row = txn
            .query_one_raw(Statement::from_string(backend, invalid))
            .await?
            .ok_or_else(|| {
                DbErr::Migration("outbox primary attempt validation unavailable".into())
            })?;
        if row.try_get::<i64>("", "count")? != 0 {
            return Err(DbErr::Migration(
                "outbox primary attempt identity is inconsistent".into(),
            ));
        }
        if txn.query_one_raw(Statement::from_string(backend,
            "SELECT 1 FROM outbox_primary_attempts p LEFT JOIN outbox_delivery_checkpoints c ON c.event_id = p.event_id WHERE c.event_id IS NULL LIMIT 1",
        )).await?.is_some() {
            return Err(DbErr::Migration("outbox orphaned primary attempt identity".into()));
        }
    }
    match backend {
        DbBackend::Postgres => {
            for (trigger, table) in [
                (
                    "outbox_capture_primary_attempt",
                    "outbox_delivery_checkpoints",
                ),
                (
                    "outbox_primary_attempt_record_guard",
                    "outbox_primary_attempts",
                ),
                (
                    "outbox_primary_attempt_no_truncate",
                    "outbox_primary_attempts",
                ),
                (
                    "outbox_exact_primary_outcome_guard",
                    "outbox_dispatch_attempts",
                ),
                ("outbox_exact_primary_recovery_guard", "sys_events"),
                ("outbox_00_primary_attempt_delete_locks", "sys_events"),
            ] {
                if nested.has_table(table).await? {
                    txn.execute_unprepared(&format!("DROP TRIGGER IF EXISTS {trigger} ON {table}"))
                        .await?;
                }
            }
            if install {
                txn.execute_unprepared(POSTGRES_PRIMARY_ATTEMPT_GUARDS)
                    .await?;
                for sql in [
                    "CREATE TRIGGER outbox_capture_primary_attempt AFTER UPDATE ON outbox_delivery_checkpoints FOR EACH ROW WHEN (OLD.primary_confirmed_at IS NULL AND NEW.primary_confirmed_at IS NOT NULL) EXECUTE FUNCTION outbox_capture_primary_attempt()",
                    "CREATE TRIGGER outbox_primary_attempt_record_guard BEFORE INSERT OR UPDATE OR DELETE ON outbox_primary_attempts FOR EACH ROW EXECUTE FUNCTION outbox_guard_primary_attempt_record()",
                    "CREATE TRIGGER outbox_primary_attempt_no_truncate BEFORE TRUNCATE ON outbox_primary_attempts FOR EACH STATEMENT EXECUTE FUNCTION outbox_guard_primary_attempt_record()",
                    "CREATE TRIGGER outbox_exact_primary_outcome_guard BEFORE UPDATE ON outbox_dispatch_attempts FOR EACH ROW WHEN (OLD.state = 'open' AND NEW.state <> 'open') EXECUTE FUNCTION outbox_guard_exact_primary_outcome()",
                    "CREATE TRIGGER outbox_exact_primary_recovery_guard BEFORE UPDATE ON sys_events FOR EACH ROW WHEN (OLD.status = 'pending' AND NEW.status = 'dispatched' AND OLD.claimed_by IS NOT NULL) EXECUTE FUNCTION outbox_guard_exact_primary_recovery()",
                    "CREATE TRIGGER outbox_00_primary_attempt_delete_locks BEFORE DELETE ON sys_events FOR EACH ROW EXECUTE FUNCTION outbox_guard_primary_attempt_delete_locks()",
                ] {
                    txn.execute_unprepared(sql).await?;
                }
            } else {
                for function in [
                    "outbox_capture_primary_attempt",
                    "outbox_guard_primary_attempt_record",
                    "outbox_guard_exact_primary_outcome",
                    "outbox_guard_exact_primary_recovery",
                    "outbox_guard_primary_attempt_delete_locks",
                ] {
                    txn.execute_unprepared(&format!("DROP FUNCTION IF EXISTS {function}()"))
                        .await?;
                }
            }
        }
        DbBackend::Sqlite => {
            for trigger in [
                "outbox_capture_primary_attempt",
                "outbox_primary_attempt_insert_guard",
                "outbox_primary_attempt_update_guard",
                "outbox_primary_attempt_delete_guard",
                "outbox_exact_primary_outcome_guard",
                "outbox_exact_primary_recovery_guard",
            ] {
                txn.execute_unprepared(&format!("DROP TRIGGER IF EXISTS {trigger}"))
                    .await?;
            }
            if install {
                txn.execute_unprepared(SQLITE_PRIMARY_ATTEMPT_GUARDS)
                    .await?;
            }
        }
        _ => unreachable!(),
    }
    if !install {
        txn.execute_unprepared("DROP TABLE IF EXISTS outbox_primary_attempts")
            .await?;
        txn.execute_unprepared("DROP INDEX IF EXISTS uq_outbox_primary_attempt_identity")
            .await?;
    }
    txn.commit().await
}

pub async fn create_outbox_primary_attempt_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    set_outbox_primary_attempt_integrity(manager, true).await
}

pub async fn drop_outbox_primary_attempt_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    set_outbox_primary_attempt_integrity(manager, false).await
}

const POSTGRES_RETRY_DEADLINE_GUARDS: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_retry_deadline() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE
    retry_limit bigint;
    base_ms bigint;
    ceiling_ms bigint;
    max_ms bigint;
    remaining bigint;
    anchor_at timestamptz;
BEGIN
    IF NEW.claimed_by IS NOT NULL AND NEW.claimed_at IS NOT NULL
       AND (NEW.claimed_by IS DISTINCT FROM OLD.claimed_by OR NEW.claimed_at IS DISTINCT FROM OLD.claimed_at) THEN
        IF NEW.next_attempt_at IS NOT NULL AND
           (NEW.claimed_at < NEW.next_attempt_at OR NEW.next_attempt_at > clock_timestamp()) THEN
            RAISE EXCEPTION 'outbox retry deadline has not elapsed' USING ERRCODE = '23514';
        END IF;
        RETURN NEW;
    END IF;
    IF OLD.status <> 'pending' OR NEW.status <> 'pending'
       OR NEW.retry_count IS NOT DISTINCT FROM OLD.retry_count THEN
        RETURN NEW;
    END IF;
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'outbox retry deadline requires READ COMMITTED' USING ERRCODE = '23514';
    END IF;
    -- The parent is already locked. Policy changes require drained claims;
    -- refuse maintenance contention rather than waiting on an earlier row.
    EXECUTE format('LOCK TABLE %I.outbox_execution_policy IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format('SELECT retry_max_attempts, retry_backoff_base_ms, retry_backoff_max_ms FROM %I.outbox_execution_policy WHERE id = 1', TG_TABLE_SCHEMA)
        INTO retry_limit, base_ms, max_ms;
    IF retry_limit IS NULL OR base_ms IS NULL OR max_ms IS NULL
       OR retry_limit NOT BETWEEN 1 AND 2147483647 OR base_ms NOT BETWEEN 1 AND 315360000000
       OR max_ms NOT BETWEEN base_ms AND 315360000000
       OR NEW.retry_count < 1 OR NEW.retry_count >= retry_limit THEN
        RAISE EXCEPTION 'outbox retry budget exhausted or unbound' USING ERRCODE = '23514';
    END IF;
    ceiling_ms := base_ms;
    remaining := NEW.retry_count - 1;
    WHILE remaining > 0 AND ceiling_ms < max_ms LOOP
        ceiling_ms := LEAST(max_ms, ceiling_ms * 2);
        remaining := remaining - 1;
    END LOOP;
    -- The application schedules using this same SQL statement clock, not a
    -- timestamp supplied by the caller or sampled before admission locks.
    anchor_at := date_trunc('milliseconds', statement_timestamp());
    IF NEW.next_attempt_at IS NULL OR NOT isfinite(NEW.next_attempt_at)
       OR NEW.next_attempt_at < anchor_at + GREATEST(1, ceiling_ms / 2) * interval '1 millisecond'
       OR NEW.next_attempt_at > anchor_at + ceiling_ms * interval '1 millisecond' THEN
        RAISE EXCEPTION 'outbox retry deadline outside durable backoff window' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $body$;

CREATE OR REPLACE FUNCTION outbox_guard_retry_intent_budget() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE
    allowed boolean;
BEGIN
    -- The structural attempt guard has already locked the event.
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'outbox retry intent requires READ COMMITTED' USING ERRCODE = '23514';
    END IF;
    EXECUTE format('LOCK TABLE %I.outbox_execution_policy IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format('SELECT EXISTS (SELECT 1 FROM %I.sys_events e CROSS JOIN %I.outbox_execution_policy p WHERE e.id = $1 AND p.id = 1 AND e.retry_count >= 0 AND e.retry_count < p.retry_max_attempts AND p.retry_max_attempts BETWEEN 1 AND 2147483647 AND p.retry_backoff_base_ms BETWEEN 1 AND 315360000000 AND p.retry_backoff_max_ms BETWEEN p.retry_backoff_base_ms AND 315360000000)', TG_TABLE_SCHEMA, TG_TABLE_SCHEMA)
        INTO allowed USING NEW.event_id;
    IF NOT allowed THEN
        RAISE EXCEPTION 'outbox dispatch intent retry budget exhausted or unbound' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $body$;
"#;

const SQLITE_RETRY_DEADLINE_GUARDS: &str = r#"
CREATE TRIGGER outbox_retry_claim_deadline_guard BEFORE UPDATE ON sys_events
WHEN NEW.claimed_by IS NOT NULL AND NEW.claimed_at IS NOT NULL
 AND (NEW.claimed_by IS NOT OLD.claimed_by OR NEW.claimed_at IS NOT OLD.claimed_at)
 AND NEW.next_attempt_at IS NOT NULL
 AND (julianday(NEW.next_attempt_at) IS NULL OR julianday(NEW.claimed_at) IS NULL
      OR julianday(NEW.claimed_at) < julianday(NEW.next_attempt_at)
      OR julianday(NEW.next_attempt_at) > julianday('now'))
BEGIN SELECT RAISE(ABORT, 'outbox retry deadline has not elapsed'); END;

CREATE TRIGGER outbox_retry_deadline_guard BEFORE UPDATE ON sys_events
WHEN OLD.status = 'pending' AND NEW.status = 'pending' AND NEW.retry_count IS NOT OLD.retry_count
BEGIN
    SELECT CASE WHEN NOT EXISTS (
        WITH RECURSIVE backoff(step, ceiling_ms, max_ms) AS (
            SELECT 1, retry_backoff_base_ms, retry_backoff_max_ms
            FROM outbox_execution_policy WHERE id = 1
              AND typeof(retry_max_attempts) = 'integer'
              AND typeof(retry_backoff_base_ms) = 'integer'
              AND typeof(retry_backoff_max_ms) = 'integer'
              AND retry_max_attempts BETWEEN 1 AND 2147483647
              AND retry_backoff_base_ms BETWEEN 1 AND 315360000000
              AND retry_backoff_max_ms BETWEEN retry_backoff_base_ms AND 315360000000
              AND typeof(NEW.retry_count) = 'integer'
              AND NEW.retry_count >= 1 AND NEW.retry_count < retry_max_attempts
            UNION ALL
            SELECT step + 1, MIN(max_ms, ceiling_ms * 2), max_ms
            FROM backoff WHERE step < NEW.retry_count AND ceiling_ms < max_ms
        )
        SELECT 1 FROM backoff
        WHERE (step = NEW.retry_count OR ceiling_ms = max_ms)
          AND typeof(NEW.next_attempt_at) = 'text'
          AND CAST(ROUND((julianday(NEW.next_attempt_at) - 2440587.5) * 86400000) AS INTEGER)
              - CAST(ROUND((julianday('now') - 2440587.5) * 86400000) AS INTEGER)
              BETWEEN MAX(1, ceiling_ms / 2) AND ceiling_ms
    ) THEN RAISE(ABORT, 'outbox retry budget or deadline outside durable policy') END;
END;

CREATE TRIGGER outbox_retry_intent_budget_guard BEFORE INSERT ON outbox_dispatch_attempts
WHEN NOT EXISTS (SELECT 1 FROM sys_events e CROSS JOIN outbox_execution_policy p
    WHERE e.id = NEW.event_id AND p.id = 1 AND e.retry_count >= 0 AND e.retry_count < p.retry_max_attempts
      AND typeof(p.retry_max_attempts) = 'integer'
      AND typeof(p.retry_backoff_base_ms) = 'integer' AND typeof(p.retry_backoff_max_ms) = 'integer'
      AND p.retry_max_attempts BETWEEN 1 AND 2147483647
      AND p.retry_backoff_base_ms BETWEEN 1 AND 315360000000
      AND p.retry_backoff_max_ms BETWEEN p.retry_backoff_base_ms AND 315360000000)
BEGIN SELECT RAISE(ABORT, 'outbox dispatch intent retry budget exhausted or unbound'); END;
"#;

/// Apply the durable equal-jitter bounds at the SQL retry scheduling boundary.
/// Existing deadlines survive policy reconfiguration; no new intent can spend
/// an exhausted budget, but existing open intents remain recoverable.
async fn set_outbox_retry_deadline_integrity(
    manager: &SchemaManager<'_>,
    install: bool,
) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    match txn.get_database_backend() {
        DbBackend::Postgres => {
            txn.execute_unprepared(
                "LOCK TABLE sys_events, outbox_dispatch_attempts IN ACCESS EXCLUSIVE MODE NOWAIT",
            )
            .await?;
            txn.execute_unprepared(
                "DROP TRIGGER IF EXISTS outbox_retry_deadline_guard ON sys_events",
            )
            .await?;
            txn.execute_unprepared("DROP TRIGGER IF EXISTS outbox_retry_intent_budget_guard ON outbox_dispatch_attempts").await?;
            if install {
                txn.execute_unprepared(POSTGRES_RETRY_DEADLINE_GUARDS)
                    .await?;
                txn.execute_unprepared("CREATE TRIGGER outbox_retry_deadline_guard BEFORE UPDATE ON sys_events FOR EACH ROW EXECUTE FUNCTION outbox_guard_retry_deadline()").await?;
                txn.execute_unprepared("CREATE TRIGGER outbox_retry_intent_budget_guard BEFORE INSERT ON outbox_dispatch_attempts FOR EACH ROW EXECUTE FUNCTION outbox_guard_retry_intent_budget()").await?;
            } else {
                txn.execute_unprepared("DROP FUNCTION IF EXISTS outbox_guard_retry_deadline()")
                    .await?;
                txn.execute_unprepared(
                    "DROP FUNCTION IF EXISTS outbox_guard_retry_intent_budget()",
                )
                .await?;
            }
        }
        DbBackend::Sqlite => {
            txn.execute_unprepared("UPDATE sys_events SET retry_count = retry_count WHERE 1 = 0")
                .await?;
            for trigger in [
                "outbox_retry_claim_deadline_guard",
                "outbox_retry_deadline_guard",
                "outbox_retry_intent_budget_guard",
            ] {
                txn.execute_unprepared(&format!("DROP TRIGGER IF EXISTS {trigger}"))
                    .await?;
            }
            if install {
                txn.execute_unprepared(SQLITE_RETRY_DEADLINE_GUARDS).await?;
            }
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox retry deadline backend".into(),
            ));
        }
    }
    txn.commit().await
}

pub async fn create_outbox_retry_deadline_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    set_outbox_retry_deadline_integrity(manager, true).await
}

pub async fn drop_outbox_retry_deadline_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    set_outbox_retry_deadline_integrity(manager, false).await
}

const POSTGRES_ATTEMPT_ACCOUNTING_GUARDS: &str = r#"
CREATE OR REPLACE FUNCTION outbox_capture_attempt_outcome() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE
    outcome text;
BEGIN
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'outbox attempt accounting requires READ COMMITTED' USING ERRCODE = '23514';
    END IF;
    outcome := CASE WHEN NEW.status = 'dispatched' THEN 'confirmed'
                    WHEN NEW.status = 'failed' OR NEW.retry_count <> OLD.retry_count THEN 'uncertain'
                    ELSE 'not_started' END;
    EXECUTE format('LOCK TABLE %I.outbox_dispatch_attempts IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format('LOCK TABLE %I.outbox_attempt_settlements IN ROW EXCLUSIVE MODE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format('INSERT INTO %I.outbox_attempt_settlements (attempt_id, event_id, expected_state) SELECT id, event_id, $1 FROM %I.outbox_dispatch_attempts WHERE event_id = $2 AND state = ''open''', TG_TABLE_SCHEMA, TG_TABLE_SCHEMA)
        USING outcome, NEW.id;
    RETURN NULL;
END $body$;

CREATE OR REPLACE FUNCTION outbox_guard_attempt_settlement_record() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE
    parent_status text;
    open_exists boolean;
    parent_exists boolean;
BEGIN
    IF TG_OP IN ('UPDATE', 'TRUNCATE') THEN
        RAISE EXCEPTION 'outbox attempt settlement record is immutable' USING ERRCODE = '23514';
    END IF;
    IF TG_OP = 'DELETE' THEN
        EXECUTE format('LOCK TABLE %I.sys_events IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
        EXECUTE format('SELECT EXISTS (SELECT 1 FROM %I.sys_events WHERE id = $1)', TG_TABLE_SCHEMA)
            INTO parent_exists USING OLD.event_id;
        IF parent_exists THEN
            RAISE EXCEPTION 'outbox attempt settlement follows event retention' USING ERRCODE = '23514';
        END IF;
        RETURN OLD;
    END IF;
    EXECUTE format('LOCK TABLE %I.sys_events IN ROW SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format('LOCK TABLE %I.outbox_dispatch_attempts IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format('SELECT status FROM %I.sys_events WHERE id = $1 AND claimed_by IS NULL AND claimed_at IS NULL FOR UPDATE NOWAIT', TG_TABLE_SCHEMA)
        INTO parent_status USING NEW.event_id;
    EXECUTE format('SELECT EXISTS (SELECT 1 FROM %I.outbox_dispatch_attempts WHERE id = $1 AND event_id = $2 AND state = ''open'')', TG_TABLE_SCHEMA)
        INTO open_exists USING NEW.attempt_id, NEW.event_id;
    IF parent_status IS NULL OR NOT open_exists
       OR (parent_status = 'dispatched' AND NEW.expected_state <> 'confirmed')
       OR (parent_status = 'failed' AND NEW.expected_state <> 'uncertain')
       OR (parent_status = 'pending' AND NEW.expected_state NOT IN ('uncertain', 'not_started')) THEN
        RAISE EXCEPTION 'outbox settlement record requires its open attempt and released parent' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $body$;

CREATE OR REPLACE FUNCTION outbox_guard_attempt_accounting() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE
    matches_outcome boolean;
BEGIN
    EXECUTE format('LOCK TABLE %I.outbox_attempt_settlements IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format('SELECT EXISTS (SELECT 1 FROM %I.outbox_attempt_settlements WHERE attempt_id = $1 AND event_id = $2 AND expected_state = $3)', TG_TABLE_SCHEMA)
        INTO matches_outcome USING OLD.id, OLD.event_id, NEW.state;
    IF NOT matches_outcome THEN
        RAISE EXCEPTION 'outbox attempt outcome does not match parent retry accounting' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $body$;

CREATE OR REPLACE FUNCTION outbox_guard_settlement_delete_locks() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
BEGIN
    EXECUTE format('LOCK TABLE %I.outbox_attempt_settlements IN ROW EXCLUSIVE MODE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format('SELECT 1 FROM %I.outbox_attempt_settlements WHERE event_id = $1 FOR UPDATE NOWAIT', TG_TABLE_SCHEMA)
        USING OLD.id;
    RETURN OLD;
END $body$;
"#;

const SQLITE_ATTEMPT_ACCOUNTING_GUARDS: &str = r#"
CREATE TRIGGER outbox_capture_attempt_outcome AFTER UPDATE ON sys_events
WHEN OLD.status = 'pending' AND OLD.claimed_by IS NOT NULL AND OLD.claimed_at IS NOT NULL
 AND NEW.claimed_by IS NULL AND NEW.claimed_at IS NULL
BEGIN
    INSERT INTO outbox_attempt_settlements (attempt_id, event_id, expected_state)
    SELECT id, event_id, CASE WHEN NEW.status = 'dispatched' THEN 'confirmed'
        WHEN NEW.status = 'failed' OR NEW.retry_count <> OLD.retry_count THEN 'uncertain'
        ELSE 'not_started' END
    FROM outbox_dispatch_attempts WHERE event_id = NEW.id AND state = 'open';
END;

CREATE TRIGGER outbox_settlement_record_insert_guard BEFORE INSERT ON outbox_attempt_settlements
WHEN EXISTS (SELECT 1 FROM outbox_attempt_settlements s WHERE s.attempt_id = NEW.attempt_id)
 OR NOT EXISTS (SELECT 1 FROM outbox_dispatch_attempts a JOIN sys_events e ON e.id = a.event_id
    WHERE a.id = NEW.attempt_id AND a.event_id = NEW.event_id AND a.state = 'open'
      AND e.claimed_by IS NULL AND e.claimed_at IS NULL
      AND ((e.status = 'dispatched' AND NEW.expected_state = 'confirmed')
        OR (e.status = 'failed' AND NEW.expected_state = 'uncertain')
        OR (e.status = 'pending' AND NEW.expected_state IN ('uncertain', 'not_started'))))
BEGIN SELECT RAISE(ABORT, 'outbox settlement record requires its open attempt and released parent'); END;

CREATE TRIGGER outbox_settlement_record_update_guard BEFORE UPDATE ON outbox_attempt_settlements
BEGIN SELECT RAISE(ABORT, 'outbox attempt settlement record is immutable'); END;

CREATE TRIGGER outbox_settlement_record_delete_guard BEFORE DELETE ON outbox_attempt_settlements
WHEN EXISTS (SELECT 1 FROM sys_events WHERE id = OLD.event_id)
BEGIN SELECT RAISE(ABORT, 'outbox attempt settlement follows event retention'); END;

CREATE TRIGGER outbox_attempt_accounting_guard BEFORE UPDATE ON outbox_dispatch_attempts
WHEN OLD.state = 'open' AND NEW.state <> 'open'
 AND NOT EXISTS (SELECT 1 FROM outbox_attempt_settlements
     WHERE attempt_id = OLD.id AND event_id = OLD.event_id AND expected_state = NEW.state)
BEGIN SELECT RAISE(ABORT, 'outbox attempt outcome does not match parent retry accounting'); END;
"#;

/// Record the parent transition's exact expected outcome before closing the
/// attempt. The deferred composite FK rejects a split commit, including on
/// SQLite when FK enforcement is enabled. Historical closed attempts are
/// intentionally not backfilled: their original retry delta is unknowable.
async fn set_outbox_attempt_accounting_integrity(
    manager: &SchemaManager<'_>,
    install: bool,
) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let nested = SchemaManager::new(&txn);
    let backend = txn.get_database_backend();
    match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared(
                "LOCK TABLE sys_events, outbox_dispatch_attempts IN ACCESS EXCLUSIVE MODE NOWAIT",
            )
            .await?;
            if nested.has_table("outbox_attempt_settlements").await? {
                txn.execute_unprepared(
                    "LOCK TABLE outbox_attempt_settlements IN ACCESS EXCLUSIVE MODE NOWAIT",
                )
                .await?;
            }
        }
        DbBackend::Sqlite => {
            txn.execute_unprepared("UPDATE sys_events SET retry_count = retry_count WHERE 1 = 0")
                .await?;
            if install {
                let fk = txn
                    .query_one_raw(Statement::from_string(backend, "PRAGMA foreign_keys"))
                    .await?
                    .ok_or_else(|| {
                        DbErr::Migration(
                            "outbox attempt accounting requires SQLite foreign keys".into(),
                        )
                    })?;
                if fk.try_get::<i64>("", "foreign_keys")? != 1 {
                    return Err(DbErr::Migration(
                        "outbox attempt accounting requires SQLite foreign keys".into(),
                    ));
                }
            }
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox attempt accounting backend".into(),
            ));
        }
    }
    if install {
        let row = txn.query_one_raw(Statement::from_string(backend,
            "SELECT COUNT(*) AS count FROM outbox_dispatch_attempts a JOIN sys_events e ON e.id = a.event_id WHERE a.state = 'open' AND (e.status <> 'pending' OR e.claimed_by IS NULL OR e.claimed_at IS NULL)",
        )).await?.ok_or_else(|| DbErr::Migration("outbox attempt accounting validation unavailable".into()))?;
        if row.try_get::<i64>("", "count")? != 0 {
            return Err(DbErr::Migration(
                "outbox unresolved settlement requires offline reconciliation".into(),
            ));
        }
        txn.execute_unprepared("CREATE UNIQUE INDEX IF NOT EXISTS uq_outbox_attempt_outcome_identity ON outbox_dispatch_attempts (event_id, id, state)").await?;
        let without_rowid = if backend == DbBackend::Sqlite {
            " WITHOUT ROWID"
        } else {
            ""
        };
        txn.execute_unprepared(&format!(
            "CREATE TABLE IF NOT EXISTS outbox_attempt_settlements (
                attempt_id UUID NOT NULL PRIMARY KEY,
                event_id UUID NOT NULL,
                expected_state VARCHAR(32) NOT NULL CHECK (expected_state IN ('confirmed', 'uncertain', 'not_started')),
                CONSTRAINT outbox_attempt_settlement_fk FOREIGN KEY (event_id, attempt_id, expected_state)
                    REFERENCES outbox_dispatch_attempts (event_id, id, state)
                    ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED
            ){without_rowid}"
        )).await?;
        txn.execute_unprepared("CREATE INDEX IF NOT EXISTS idx_outbox_attempt_settlements_event ON outbox_attempt_settlements (event_id)").await?;
        let row = txn.query_one_raw(Statement::from_string(backend,
            "SELECT COUNT(*) AS count FROM outbox_attempt_settlements s LEFT JOIN outbox_dispatch_attempts a ON a.id = s.attempt_id AND a.event_id = s.event_id AND a.state = s.expected_state WHERE a.id IS NULL",
        )).await?.ok_or_else(|| DbErr::Migration("outbox attempt settlement record validation unavailable".into()))?;
        if row.try_get::<i64>("", "count")? != 0 {
            return Err(DbErr::Migration(
                "invalid outbox attempt settlement record".into(),
            ));
        }
    }
    match backend {
        DbBackend::Postgres => {
            for (trigger, table) in [
                ("outbox_capture_attempt_outcome", "sys_events"),
                ("outbox_00_settlement_delete_locks", "sys_events"),
                (
                    "outbox_attempt_accounting_guard",
                    "outbox_dispatch_attempts",
                ),
                (
                    "outbox_settlement_record_guard",
                    "outbox_attempt_settlements",
                ),
                (
                    "outbox_settlement_record_no_truncate",
                    "outbox_attempt_settlements",
                ),
            ] {
                if nested.has_table(table).await? {
                    txn.execute_unprepared(&format!("DROP TRIGGER IF EXISTS {trigger} ON {table}"))
                        .await?;
                }
            }
            if install {
                txn.execute_unprepared(POSTGRES_ATTEMPT_ACCOUNTING_GUARDS)
                    .await?;
                for sql in [
                    "CREATE TRIGGER outbox_capture_attempt_outcome AFTER UPDATE ON sys_events FOR EACH ROW WHEN (OLD.status = 'pending' AND OLD.claimed_by IS NOT NULL AND OLD.claimed_at IS NOT NULL AND NEW.claimed_by IS NULL AND NEW.claimed_at IS NULL) EXECUTE FUNCTION outbox_capture_attempt_outcome()",
                    "CREATE TRIGGER outbox_00_settlement_delete_locks BEFORE DELETE ON sys_events FOR EACH ROW EXECUTE FUNCTION outbox_guard_settlement_delete_locks()",
                    "CREATE TRIGGER outbox_attempt_accounting_guard BEFORE UPDATE ON outbox_dispatch_attempts FOR EACH ROW WHEN (OLD.state = 'open' AND NEW.state <> 'open') EXECUTE FUNCTION outbox_guard_attempt_accounting()",
                    "CREATE TRIGGER outbox_settlement_record_guard BEFORE INSERT OR UPDATE OR DELETE ON outbox_attempt_settlements FOR EACH ROW EXECUTE FUNCTION outbox_guard_attempt_settlement_record()",
                    "CREATE TRIGGER outbox_settlement_record_no_truncate BEFORE TRUNCATE ON outbox_attempt_settlements FOR EACH STATEMENT EXECUTE FUNCTION outbox_guard_attempt_settlement_record()",
                ] {
                    txn.execute_unprepared(sql).await?;
                }
            } else {
                for function in [
                    "outbox_capture_attempt_outcome",
                    "outbox_guard_settlement_delete_locks",
                    "outbox_guard_attempt_accounting",
                    "outbox_guard_attempt_settlement_record",
                ] {
                    txn.execute_unprepared(&format!("DROP FUNCTION IF EXISTS {function}()"))
                        .await?;
                }
            }
        }
        DbBackend::Sqlite => {
            for trigger in [
                "outbox_capture_attempt_outcome",
                "outbox_attempt_accounting_guard",
                "outbox_settlement_record_insert_guard",
                "outbox_settlement_record_update_guard",
                "outbox_settlement_record_delete_guard",
            ] {
                txn.execute_unprepared(&format!("DROP TRIGGER IF EXISTS {trigger}"))
                    .await?;
            }
            if install {
                txn.execute_unprepared(SQLITE_ATTEMPT_ACCOUNTING_GUARDS)
                    .await?;
            }
        }
        _ => unreachable!(),
    }
    if !install {
        txn.execute_unprepared("DROP TABLE IF EXISTS outbox_attempt_settlements")
            .await?;
        txn.execute_unprepared("DROP INDEX IF EXISTS uq_outbox_attempt_outcome_identity")
            .await?;
    }
    txn.commit().await
}

pub async fn create_outbox_attempt_accounting_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    set_outbox_attempt_accounting_integrity(manager, true).await
}

pub async fn drop_outbox_attempt_accounting_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    set_outbox_attempt_accounting_integrity(manager, false).await
}

const POSTGRES_CHECKPOINT_OUTCOME_GUARD: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_checkpoint_outcome() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE
    orphaned boolean;
BEGIN
    -- Structural attempt guard already owns the parent. Do not wait on
    -- a checkpoint maintenance fence in the reverse relation order.
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'outbox checkpoint outcome requires READ COMMITTED' USING ERRCODE = '23514';
    END IF;
    EXECUTE format('LOCK TABLE %I.outbox_delivery_checkpoints IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format(
        'SELECT EXISTS (SELECT 1 FROM %I.outbox_delivery_checkpoints c WHERE c.event_id = $1 AND c.primary_confirmed_at IS NOT NULL AND ($2 = ''not_started'' OR c.primary_confirmed_at < $3 OR c.primary_confirmed_at > $4) AND NOT EXISTS (SELECT 1 FROM %I.outbox_dispatch_attempts a WHERE a.event_id = c.event_id AND a.id <> $5 AND a.state IN (''confirmed'', ''uncertain'') AND a.started_at <= c.primary_confirmed_at AND a.finished_at >= c.primary_confirmed_at))',
        TG_TABLE_SCHEMA, TG_TABLE_SCHEMA
    ) INTO orphaned USING OLD.event_id, NEW.state, OLD.started_at, NEW.finished_at, OLD.id;
    IF orphaned THEN
        RAISE EXCEPTION 'outbox attempt closure would invalidate primary confirmation evidence' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $body$;
"#;

const SQLITE_CHECKPOINT_OUTCOME_GUARD: &str = r#"
CREATE TRIGGER outbox_checkpoint_outcome_guard BEFORE UPDATE ON outbox_dispatch_attempts
WHEN OLD.state = 'open' AND NEW.state IN ('confirmed', 'uncertain', 'not_started')
 AND EXISTS (SELECT 1 FROM outbox_delivery_checkpoints c WHERE c.event_id = OLD.event_id
     AND c.primary_confirmed_at IS NOT NULL
     AND (NEW.state = 'not_started'
          OR julianday(c.primary_confirmed_at) IS NULL
          OR julianday(OLD.started_at) IS NULL OR julianday(NEW.finished_at) IS NULL
          OR julianday(c.primary_confirmed_at) < julianday(OLD.started_at)
          OR julianday(c.primary_confirmed_at) > julianday(NEW.finished_at))
     AND NOT EXISTS (SELECT 1 FROM outbox_dispatch_attempts a WHERE a.event_id = c.event_id
         AND a.id <> OLD.id AND a.state IN ('confirmed', 'uncertain')
         AND julianday(a.started_at) <= julianday(c.primary_confirmed_at)
         AND julianday(a.finished_at) >= julianday(c.primary_confirmed_at)))
BEGIN SELECT RAISE(ABORT, 'outbox attempt closure would invalidate primary confirmation evidence'); END;
"#;

/// Confirmed primary evidence must retain a non-cancelled attempt interval
/// throughout settlement. Inherited evidence can remain attached to an older
/// closed interval; a later pre-publication cancellation must not erase it.
async fn set_outbox_checkpoint_outcome_integrity(
    manager: &SchemaManager<'_>,
    install: bool,
) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let backend = txn.get_database_backend();
    match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared("LOCK TABLE sys_events, outbox_dispatch_attempts, outbox_delivery_checkpoints IN ACCESS EXCLUSIVE MODE NOWAIT").await?;
        }
        DbBackend::Sqlite => {
            txn.execute_unprepared("UPDATE sys_events SET retry_count = retry_count WHERE 1 = 0")
                .await?;
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox checkpoint outcome backend".into(),
            ));
        }
    }
    if install {
        let invalid = match backend {
            DbBackend::Postgres => {
                "SELECT COUNT(*) AS count FROM outbox_delivery_checkpoints c WHERE c.primary_confirmed_at IS NOT NULL AND NOT EXISTS (SELECT 1 FROM outbox_dispatch_attempts a WHERE a.event_id = c.event_id AND a.state IN ('open', 'confirmed', 'uncertain') AND a.started_at <= c.primary_confirmed_at AND (a.finished_at IS NULL OR a.finished_at >= c.primary_confirmed_at))"
            }
            DbBackend::Sqlite => {
                "SELECT COUNT(*) AS count FROM outbox_delivery_checkpoints c WHERE c.primary_confirmed_at IS NOT NULL AND NOT EXISTS (SELECT 1 FROM outbox_dispatch_attempts a WHERE a.event_id = c.event_id AND a.state IN ('open', 'confirmed', 'uncertain') AND julianday(a.started_at) <= julianday(c.primary_confirmed_at) AND (a.finished_at IS NULL OR julianday(a.finished_at) >= julianday(c.primary_confirmed_at)))"
            }
            _ => unreachable!(),
        };
        let row = txn
            .query_one_raw(Statement::from_string(backend, invalid))
            .await?
            .ok_or_else(|| {
                DbErr::Migration("outbox checkpoint outcome validation unavailable".into())
            })?;
        if row.try_get::<i64>("", "count")? != 0 {
            return Err(DbErr::Migration("outbox confirmation has no non-cancelled attempt interval; offline reconciliation required".into()));
        }
    }
    match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared("DROP TRIGGER IF EXISTS outbox_checkpoint_outcome_guard ON outbox_dispatch_attempts").await?;
            if install {
                txn.execute_unprepared(POSTGRES_CHECKPOINT_OUTCOME_GUARD)
                    .await?;
                txn.execute_unprepared("CREATE TRIGGER outbox_checkpoint_outcome_guard BEFORE UPDATE ON outbox_dispatch_attempts FOR EACH ROW WHEN (OLD.state = 'open' AND NEW.state IN ('confirmed', 'uncertain', 'not_started')) EXECUTE FUNCTION outbox_guard_checkpoint_outcome()").await?;
            } else {
                txn.execute_unprepared("DROP FUNCTION IF EXISTS outbox_guard_checkpoint_outcome()")
                    .await?;
            }
        }
        DbBackend::Sqlite => {
            txn.execute_unprepared("DROP TRIGGER IF EXISTS outbox_checkpoint_outcome_guard")
                .await?;
            if install {
                txn.execute_unprepared(SQLITE_CHECKPOINT_OUTCOME_GUARD)
                    .await?;
            }
        }
        _ => unreachable!(),
    }
    txn.commit().await
}

pub async fn create_outbox_checkpoint_outcome_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    set_outbox_checkpoint_outcome_integrity(manager, true).await
}

pub async fn drop_outbox_checkpoint_outcome_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    set_outbox_checkpoint_outcome_integrity(manager, false).await
}

const POSTGRES_DELIVERY_TIME_GUARD: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_delivery_time() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE
    now_at timestamptz;
    floor_ms bigint;
    ttl_ms bigint;
    claim_at timestamptz;
    event_created_at timestamptz;
    requires_live boolean;
    stamp timestamptz;
BEGIN
    -- Named after the structural guards: those guards have already acquired
    -- the exact parent row NOWAIT. Do not acquire a policy/clock row lock
    -- in the reverse order; their committed facts suffice under READ COMMITTED.
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'outbox delivery time requires READ COMMITTED' USING ERRCODE = '23514';
    END IF;
    IF TG_TABLE_NAME = 'outbox_dispatch_attempts' THEN
        requires_live := TG_OP = 'INSERT';
        IF requires_live THEN
            stamp := NEW.started_at;
        ELSE
            stamp := NEW.finished_at;
        END IF;
    ELSIF TG_TABLE_NAME = 'outbox_delivery_checkpoints' THEN
        requires_live := true;
        stamp := NEW.primary_confirmed_at;
    ELSE
        RAISE EXCEPTION 'unsupported outbox delivery time guard' USING ERRCODE = '23514';
    END IF;
    EXECUTE format('LOCK TABLE %I.outbox_temporal_clock IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format('SELECT high_water_ms FROM %I.outbox_temporal_clock WHERE id = 1', TG_TABLE_SCHEMA)
        INTO floor_ms;
    IF requires_live THEN
        EXECUTE format('LOCK TABLE %I.outbox_execution_policy IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
        EXECUTE format('SELECT claim_ttl_ms FROM %I.outbox_execution_policy WHERE id = 1', TG_TABLE_SCHEMA)
            INTO ttl_ms;
        EXECUTE format('SELECT claimed_at, created_at FROM %I.sys_events WHERE id = $1 AND status = ''pending'' AND claimed_by IS NOT NULL', TG_TABLE_SCHEMA)
            INTO claim_at, event_created_at USING NEW.event_id;
    END IF;
    now_at := clock_timestamp();
    IF floor_ms IS NULL OR floor(extract(epoch FROM now_at) * 1000) < floor_ms
       OR (stamp IS NOT NULL AND (NOT isfinite(stamp) OR stamp > now_at)) THEN
        RAISE EXCEPTION 'outbox delivery timestamp exceeds temporal authority' USING ERRCODE = '23514';
    END IF;
    IF requires_live AND (ttl_ms IS NULL OR claim_at IS NULL OR event_created_at IS NULL
        OR claim_at > now_at OR now_at - claim_at >= ttl_ms * interval '1 millisecond'
        OR (stamp IS NOT NULL AND (stamp < claim_at OR stamp < event_created_at))) THEN
        RAISE EXCEPTION 'outbox delivery evidence requires a live claim' USING ERRCODE = '23514';
    END IF;
    -- Closing an interrupted attempt intentionally does not require the old
    -- claim to be live. The structural guard checks the parent transition.
    IF TG_TABLE_NAME = 'outbox_dispatch_attempts' AND TG_OP = 'UPDATE' THEN
        IF NEW.finished_at IS NULL OR NEW.finished_at < OLD.started_at THEN
            RAISE EXCEPTION 'invalid outbox attempt completion timestamp' USING ERRCODE = '23514';
        END IF;
    END IF;
    RETURN NEW;
END $body$;
"#;

// SQLite uses actual parsed time, not lexical timestamp comparison. Rounded
// milliseconds are used for persisted instants and lease comparisons; the
// floor check uses exactly the clock authority's own observation expression.
const SQLITE_DELIVERY_TIME_GUARDS: &str = r#"
CREATE TRIGGER outbox_attempt_time_insert_guard BEFORE INSERT ON outbox_dispatch_attempts
WHEN typeof(NEW.started_at) <> 'text' OR julianday(NEW.started_at) IS NULL
 OR julianday(NEW.started_at) > julianday('now')
 OR NOT EXISTS (SELECT 1 FROM outbox_temporal_clock WHERE id = 1
     AND high_water_ms <= CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER))
 OR NOT EXISTS (SELECT 1 FROM sys_events e CROSS JOIN outbox_execution_policy p
     WHERE e.id = NEW.event_id AND e.status = 'pending' AND e.claimed_by = NEW.claim_token
       AND p.id = 1 AND p.claim_ttl_ms IS NOT NULL
       AND julianday(e.claimed_at) <= julianday('now')
       AND CAST(ROUND((julianday('now') - 2440587.5) * 86400000) AS INTEGER)
         - CAST(ROUND((julianday(e.claimed_at) - 2440587.5) * 86400000) AS INTEGER) < p.claim_ttl_ms
       AND julianday(NEW.started_at) >= julianday(e.claimed_at)
       AND julianday(NEW.started_at) >= julianday(e.created_at))
BEGIN SELECT RAISE(ABORT, 'outbox attempt timestamp requires a live claim and temporal authority'); END;

CREATE TRIGGER outbox_attempt_time_update_guard BEFORE UPDATE ON outbox_dispatch_attempts
WHEN typeof(NEW.finished_at) <> 'text' OR julianday(NEW.finished_at) IS NULL
 OR julianday(NEW.finished_at) < julianday(OLD.started_at)
 OR julianday(OLD.started_at) IS NULL OR julianday(NEW.finished_at) > julianday('now')
 OR NOT EXISTS (SELECT 1 FROM outbox_temporal_clock WHERE id = 1
     AND high_water_ms <= CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER))
BEGIN SELECT RAISE(ABORT, 'outbox attempt completion exceeds temporal authority'); END;

CREATE TRIGGER outbox_checkpoint_time_update_guard BEFORE UPDATE ON outbox_delivery_checkpoints
WHEN (OLD.local_required IS NULL AND NEW.local_required IS NOT NULL)
   OR (OLD.primary_confirmed_at IS NULL AND NEW.primary_confirmed_at IS NOT NULL)
BEGIN
    SELECT CASE WHEN NOT EXISTS (SELECT 1 FROM outbox_temporal_clock WHERE id = 1
        AND high_water_ms <= CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER))
        OR NOT EXISTS (SELECT 1 FROM sys_events e JOIN outbox_dispatch_attempts a ON a.event_id = e.id
            CROSS JOIN outbox_execution_policy p
            WHERE e.id = NEW.event_id AND e.status = 'pending' AND a.state = 'open'
              AND a.claim_token = e.claimed_by AND p.id = 1 AND p.claim_ttl_ms IS NOT NULL
              AND julianday(e.claimed_at) <= julianday('now')
              AND CAST(ROUND((julianday('now') - 2440587.5) * 86400000) AS INTEGER)
                - CAST(ROUND((julianday(e.claimed_at) - 2440587.5) * 86400000) AS INTEGER) < p.claim_ttl_ms
              AND (NEW.primary_confirmed_at IS NULL OR
                  (typeof(NEW.primary_confirmed_at) = 'text'
                   AND julianday(NEW.primary_confirmed_at) >= julianday(e.created_at)
                   AND julianday(NEW.primary_confirmed_at) >= julianday(e.claimed_at)
                   AND julianday(NEW.primary_confirmed_at) >= julianday(a.started_at)
                   AND julianday(NEW.primary_confirmed_at) <= julianday('now'))))
        THEN RAISE(ABORT, 'outbox checkpoint timestamp requires a live claim and temporal authority') END;
END;
"#;

async fn set_outbox_delivery_time_integrity(
    manager: &SchemaManager<'_>,
    install: bool,
) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let backend = txn.get_database_backend();
    match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared("LOCK TABLE sys_events, outbox_dispatch_attempts, outbox_delivery_checkpoints IN ACCESS EXCLUSIVE MODE NOWAIT").await?;
        }
        DbBackend::Sqlite => {
            txn.execute_unprepared("UPDATE sys_events SET retry_count = retry_count WHERE 1 = 0")
                .await?;
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox delivery time backend".into(),
            ));
        }
    }
    if install {
        // Do not repair historical evidence by guessing acceptance times.
        // Confirmations must belong to at least one recorded attempt interval.
        let invalid = match backend {
            DbBackend::Postgres => {
                r#"
SELECT COUNT(*) AS count FROM (
    SELECT a.event_id FROM outbox_dispatch_attempts a JOIN sys_events e ON e.id = a.event_id
    WHERE NOT isfinite(a.started_at) OR a.started_at < e.created_at OR a.started_at > clock_timestamp()
       OR (a.finished_at IS NOT NULL AND (NOT isfinite(a.finished_at) OR a.finished_at < a.started_at OR a.finished_at > clock_timestamp()))
    UNION ALL
    SELECT c.event_id FROM outbox_delivery_checkpoints c JOIN sys_events e ON e.id = c.event_id
    WHERE c.primary_confirmed_at IS NOT NULL AND
       (NOT isfinite(c.primary_confirmed_at) OR c.primary_confirmed_at < e.created_at OR c.primary_confirmed_at > clock_timestamp()
        OR NOT EXISTS (SELECT 1 FROM outbox_dispatch_attempts a WHERE a.event_id = c.event_id
             AND a.started_at <= c.primary_confirmed_at AND (a.finished_at IS NULL OR a.finished_at >= c.primary_confirmed_at)))
) invalid
"#
            }
            DbBackend::Sqlite => {
                r#"
SELECT COUNT(*) AS count FROM (
    SELECT a.event_id FROM outbox_dispatch_attempts a JOIN sys_events e ON e.id = a.event_id
    WHERE typeof(a.started_at) <> 'text' OR julianday(a.started_at) IS NULL OR julianday(e.created_at) IS NULL
       OR julianday(a.started_at) < julianday(e.created_at) OR julianday(a.started_at) > julianday('now')
       OR (a.finished_at IS NOT NULL AND (typeof(a.finished_at) <> 'text' OR julianday(a.finished_at) IS NULL
            OR julianday(a.finished_at) < julianday(a.started_at) OR julianday(a.finished_at) > julianday('now')))
    UNION ALL
    SELECT c.event_id FROM outbox_delivery_checkpoints c JOIN sys_events e ON e.id = c.event_id
    WHERE c.primary_confirmed_at IS NOT NULL AND
       (typeof(c.primary_confirmed_at) <> 'text' OR julianday(c.primary_confirmed_at) IS NULL OR julianday(e.created_at) IS NULL
        OR julianday(c.primary_confirmed_at) < julianday(e.created_at) OR julianday(c.primary_confirmed_at) > julianday('now')
        OR NOT EXISTS (SELECT 1 FROM outbox_dispatch_attempts a WHERE a.event_id = c.event_id
             AND julianday(a.started_at) <= julianday(c.primary_confirmed_at)
             AND (a.finished_at IS NULL OR julianday(a.finished_at) >= julianday(c.primary_confirmed_at))))
) invalid
"#
            }
            _ => unreachable!(),
        };
        let row = txn
            .query_one_raw(Statement::from_string(backend, invalid))
            .await?
            .ok_or_else(|| {
                DbErr::Migration("outbox delivery time validation unavailable".into())
            })?;
        if row.try_get::<i64>("", "count")? != 0 {
            return Err(DbErr::Migration(
                "invalid outbox delivery timestamps; offline reconciliation required".into(),
            ));
        }
    }
    match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared(
                "DROP TRIGGER IF EXISTS outbox_time_guard ON outbox_dispatch_attempts",
            )
            .await?;
            txn.execute_unprepared(
                "DROP TRIGGER IF EXISTS outbox_time_guard ON outbox_delivery_checkpoints",
            )
            .await?;
            if install {
                txn.execute_unprepared(POSTGRES_DELIVERY_TIME_GUARD).await?;
                txn.execute_unprepared("CREATE TRIGGER outbox_time_guard BEFORE INSERT OR UPDATE ON outbox_dispatch_attempts FOR EACH ROW EXECUTE FUNCTION outbox_guard_delivery_time()").await?;
                txn.execute_unprepared("CREATE TRIGGER outbox_time_guard BEFORE UPDATE ON outbox_delivery_checkpoints FOR EACH ROW WHEN ((OLD.local_required IS NULL AND NEW.local_required IS NOT NULL) OR (OLD.primary_confirmed_at IS NULL AND NEW.primary_confirmed_at IS NOT NULL)) EXECUTE FUNCTION outbox_guard_delivery_time()").await?;
            } else {
                txn.execute_unprepared("DROP FUNCTION IF EXISTS outbox_guard_delivery_time()")
                    .await?;
            }
        }
        DbBackend::Sqlite => {
            for trigger in [
                "outbox_attempt_time_insert_guard",
                "outbox_attempt_time_update_guard",
                "outbox_checkpoint_time_update_guard",
            ] {
                txn.execute_unprepared(&format!("DROP TRIGGER IF EXISTS {trigger}"))
                    .await?;
            }
            if install {
                txn.execute_unprepared(SQLITE_DELIVERY_TIME_GUARDS).await?;
            }
        }
        _ => unreachable!(),
    }
    txn.commit().await
}

pub async fn create_outbox_delivery_time_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    set_outbox_delivery_time_integrity(manager, true).await
}

pub async fn drop_outbox_delivery_time_integrity(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    set_outbox_delivery_time_integrity(manager, false).await
}

const POSTGRES_ATTEMPT_SETTLEMENT_GUARDS: &str = r#"
CREATE OR REPLACE FUNCTION outbox_preflight_attempt_settlement() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
BEGIN
    IF ROW(NEW.status, NEW.retry_count, NEW.next_attempt_at, NEW.last_error,
           NEW.claimed_by, NEW.claimed_at, NEW.dispatched_at)
       IS NOT DISTINCT FROM
       ROW(OLD.status, OLD.retry_count, OLD.next_attempt_at, OLD.last_error,
           OLD.claimed_by, OLD.claimed_at, OLD.dispatched_at) THEN
        RETURN NEW;
    END IF;
    -- The immediate event guard reads attempt history under the source lock.
    EXECUTE format('LOCK TABLE %I.outbox_dispatch_attempts IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
    -- A row-lock-only child insertion does not advance the parent's MVCC
    -- version. A stale snapshot must not authorize releasing that parent.
    IF (NEW.status <> 'pending' OR NEW.claimed_by IS NULL OR NEW.claimed_at IS NULL)
       AND current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'outbox attempt settlement requires READ COMMITTED' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $body$;

CREATE OR REPLACE FUNCTION outbox_check_attempt_settlement() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE
    inconsistent boolean;
BEGIN
    -- Read the final state, not the queued NEW tuple: the canonical relay
    -- updates the event before it closes the attempt in this transaction.
    EXECUTE format(
        'SELECT EXISTS (SELECT 1 FROM %I.sys_events e JOIN %I.outbox_dispatch_attempts a ON a.event_id = e.id WHERE e.id = $1 AND a.state = ''open'' AND (e.status <> ''pending'' OR e.claimed_by IS NULL OR e.claimed_at IS NULL))',
        TG_TABLE_SCHEMA, TG_TABLE_SCHEMA
    ) INTO inconsistent USING NEW.id;
    IF inconsistent THEN
        RAISE EXCEPTION 'outbox event settlement must close its open attempt in the same transaction' USING ERRCODE = '23514';
    END IF;
    RETURN NULL;
END $body$;
"#;

/// Require complete event/attempt settlement at the PostgreSQL commit
/// boundary. SQLite has no deferred user-defined constraint triggers;
/// canonical runtime settlement checks its write set on both backends.
async fn set_outbox_attempt_settlement_integrity(
    manager: &SchemaManager<'_>,
    install: bool,
) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let backend = txn.get_database_backend();
    match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared(
                "LOCK TABLE sys_events, outbox_dispatch_attempts IN ACCESS EXCLUSIVE MODE NOWAIT",
            )
            .await?;
        }
        DbBackend::Sqlite => {
            if !install {
                return Ok(());
            }
            txn.execute_unprepared("UPDATE sys_events SET retry_count = retry_count WHERE 1 = 0")
                .await?;
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox attempt settlement backend".into(),
            ));
        }
    }
    if install {
        let row = txn.query_one_raw(Statement::from_string(backend,
            "SELECT COUNT(*) AS count FROM sys_events e JOIN outbox_dispatch_attempts a ON a.event_id = e.id WHERE a.state = 'open' AND (e.status <> 'pending' OR e.claimed_by IS NULL OR e.claimed_at IS NULL)",
        )).await?.ok_or_else(|| DbErr::Migration("outbox attempt settlement validation unavailable".into()))?;
        if row.try_get::<i64>("", "count")? != 0 {
            return Err(DbErr::Migration("outbox unresolved attempt on unclaimed or terminal event; offline reconciliation required".into()));
        }
    }
    if backend == DbBackend::Postgres {
        txn.execute_unprepared(
            "DROP TRIGGER IF EXISTS outbox_attempt_settlement_constraint ON sys_events",
        )
        .await?;
        txn.execute_unprepared(
            "DROP TRIGGER IF EXISTS outbox_00_attempt_settlement_preflight ON sys_events",
        )
        .await?;
        if install {
            txn.execute_unprepared(POSTGRES_ATTEMPT_SETTLEMENT_GUARDS)
                .await?;
            txn.execute_unprepared("CREATE TRIGGER outbox_00_attempt_settlement_preflight BEFORE UPDATE ON sys_events FOR EACH ROW EXECUTE FUNCTION outbox_preflight_attempt_settlement()").await?;
            txn.execute_unprepared("CREATE CONSTRAINT TRIGGER outbox_attempt_settlement_constraint AFTER UPDATE ON sys_events DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN ((NEW.status <> 'pending' OR NEW.claimed_by IS NULL OR NEW.claimed_at IS NULL) AND (OLD.status IS DISTINCT FROM NEW.status OR OLD.claimed_by IS DISTINCT FROM NEW.claimed_by OR OLD.claimed_at IS DISTINCT FROM NEW.claimed_at)) EXECUTE FUNCTION outbox_check_attempt_settlement()").await?;
        } else {
            txn.execute_unprepared("DROP FUNCTION IF EXISTS outbox_check_attempt_settlement()")
                .await?;
            txn.execute_unprepared("DROP FUNCTION IF EXISTS outbox_preflight_attempt_settlement()")
                .await?;
        }
    }
    txn.commit().await
}

pub async fn create_outbox_attempt_settlement_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    set_outbox_attempt_settlement_integrity(manager, true).await
}

pub async fn drop_outbox_attempt_settlement_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    set_outbox_attempt_settlement_integrity(manager, false).await
}

const POSTGRES_POLICY_RELATION_LOCK_FENCES: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_policy_relation_locks() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
BEGIN
    IF TG_TABLE_NAME = 'outbox_execution_policy' AND TG_OP = 'UPDATE' THEN
        -- Only reconfiguration needs the event drain query. The claim
        -- guard's unchanged singleton write must retain its MVCC fence.
        IF ROW(NEW.max_in_flight, NEW.claim_ttl_ms, NEW.retry_max_attempts,
               NEW.retry_backoff_base_ms, NEW.retry_backoff_max_ms)
           IS DISTINCT FROM
           ROW(OLD.max_in_flight, OLD.claim_ttl_ms, OLD.retry_max_attempts,
               OLD.retry_backoff_base_ms, OLD.retry_backoff_max_ms) THEN
            EXECUTE format('LOCK TABLE %I.sys_events IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
        END IF;
        RETURN NEW;
    ELSIF TG_TABLE_NAME = 'owner_operation_receipts' AND TG_OP = 'DELETE' THEN
        -- The existing retention guard reads the clock after locking the
        -- receipt and policy. A late read must never wait behind DDL.
        EXECUTE format('LOCK TABLE %I.outbox_temporal_clock IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'unsupported outbox policy relation lock fence' USING ERRCODE = '23514';
END $body$;
"#;

async fn set_outbox_policy_relation_lock_fences(
    manager: &SchemaManager<'_>,
    install: bool,
) -> Result<(), DbErr> {
    let db = manager.get_connection();
    match db.get_database_backend() {
        DbBackend::Postgres => {
            let txn = db.begin().await?;
            txn.execute_unprepared(
                "LOCK TABLE outbox_execution_policy, owner_operation_receipts IN ACCESS EXCLUSIVE MODE NOWAIT",
            ).await?;
            if install {
                txn.execute_unprepared(POSTGRES_POLICY_RELATION_LOCK_FENCES)
                    .await?;
            }
            for (table, timing) in [
                ("outbox_execution_policy", "BEFORE UPDATE"),
                ("owner_operation_receipts", "BEFORE DELETE"),
            ] {
                txn.execute_unprepared(&format!(
                    "DROP TRIGGER IF EXISTS outbox_00_policy_relation_lock_fence ON {table}"
                ))
                .await?;
                if install {
                    txn.execute_unprepared(&format!(
                        "CREATE TRIGGER outbox_00_policy_relation_lock_fence {timing} ON {table} FOR EACH ROW EXECUTE FUNCTION outbox_guard_policy_relation_locks()"
                    )).await?;
                }
            }
            if !install {
                txn.execute_unprepared(
                    "DROP FUNCTION IF EXISTS outbox_guard_policy_relation_locks()",
                )
                .await?;
            }
            txn.commit().await
        }
        DbBackend::Sqlite => Ok(()),
        _ => Err(DbErr::Migration(
            "unsupported outbox policy relation lock backend".into(),
        )),
    }
}

/// Extend relation preflight to policy changes and direct receipt deletion.
pub async fn create_outbox_policy_relation_lock_fences(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    set_outbox_policy_relation_lock_fences(manager, true).await
}

pub async fn drop_outbox_policy_relation_lock_fences(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    set_outbox_policy_relation_lock_fences(manager, false).await
}

#[derive(DeriveMigrationName)]
pub struct OutboxRelationLockFencesMigration;

#[async_trait::async_trait]
impl MigrationTrait for OutboxRelationLockFencesMigration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        create_outbox_relation_lock_fences(manager).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        drop_outbox_relation_lock_fences(manager).await
    }
}

/// Creates the `sys_events` table owned by `rustok-outbox`.
///
/// This is the only definition of the table shape. Module and test schemas
/// reach it through [`SysEventsMigration`]; the platform migrator reaches it
/// through the append-only wrapper `m20260211_000002_create_sys_events`, which
/// delegates here instead of carrying a second copy of the DDL. A column added
/// to the outbox therefore lands in both migrators with one edit.
///
/// The table alone carries no secondary index: each access path owns a helper
/// next to the query it serves ([`create_sys_events_claim_index`] for the relay
/// claim, [`create_sys_events_retention_index`] for the delivered-event prune).
pub async fn create_sys_events_schema(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    manager
        .create_table(
            Table::create()
                .table(SysEvents::Table)
                .if_not_exists()
                .col(
                    ColumnDef::new(SysEvents::Id)
                        .uuid()
                        .not_null()
                        .primary_key(),
                )
                .col(ColumnDef::new(SysEvents::TenantId).uuid())
                .col(
                    ColumnDef::new(SysEvents::EventType)
                        .string_len(255)
                        .not_null(),
                )
                .col(
                    ColumnDef::new(SysEvents::SchemaVersion)
                        .small_integer()
                        .not_null(),
                )
                .col(ColumnDef::new(SysEvents::Payload).json_binary().not_null())
                .col(ColumnDef::new(SysEvents::Status).string_len(32).not_null())
                .col(
                    ColumnDef::new(SysEvents::RetryCount)
                        .integer()
                        .not_null()
                        .default(0),
                )
                .col(ColumnDef::new(SysEvents::NextAttemptAt).timestamp_with_time_zone())
                .col(ColumnDef::new(SysEvents::LastError).string_len(2048))
                .col(ColumnDef::new(SysEvents::ClaimedBy).string_len(128))
                .col(ColumnDef::new(SysEvents::ClaimedAt).timestamp_with_time_zone())
                .col(
                    ColumnDef::new(SysEvents::CreatedAt)
                        .timestamp_with_time_zone()
                        .not_null(),
                )
                .col(ColumnDef::new(SysEvents::DispatchedAt).timestamp_with_time_zone())
                .to_owned(),
        )
        .await?;
    Ok(())
}

/// Drops the outbox table for a full schema rollback.
///
/// The drop is idempotent: both migrators may roll back the same database, and
/// the second rollback must not fail on an already absent table.
pub async fn drop_sys_events_schema(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    manager
        .drop_table(Table::drop().table(SysEvents::Table).if_exists().to_owned())
        .await
}

/// Creates the index a relay claim batch is read through.
///
/// The claim is `status = 'pending'` plus the liveness conditions on
/// `claimed_at` / `next_attempt_at`, read in `ORDER BY created_at LIMIT
/// batch_size`. The index therefore leads with the status it filters on and
/// carries the column it orders by, so the relay reads one ordered range of the
/// claimable generation instead of sorting the whole pending set on every
/// iteration. The liveness columns stay residual predicates of that same read:
/// a never-claimed, due row passes both, and an abandoned claim is an old row
/// and is therefore at the head of the same range.
///
/// The platform migrator invokes this helper as an append-only migration, while
/// standalone owner/test schemas obtain the same index through
/// [`SysEventsMigration`].
pub async fn create_sys_events_claim_index(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    manager
        .create_index(
            Index::create()
                .if_not_exists()
                .name("idx_sys_events_pending_created_at")
                .table(SysEvents::Table)
                .col(SysEvents::Status)
                .col(SysEvents::CreatedAt)
                .to_owned(),
        )
        .await?;
    Ok(())
}

/// Drops the relay claim index created by [`create_sys_events_claim_index`].
pub async fn drop_sys_events_claim_index(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    manager
        .drop_index(
            Index::drop()
                .if_exists()
                .name("idx_sys_events_pending_created_at")
                .table(SysEvents::Table)
                .to_owned(),
        )
        .await?;
    Ok(())
}

/// Creates the index the delivered-event retention prune is read through.
///
/// The Outbox relay's retention worker selects
/// `status = 'dispatched'` rows whose `dispatched_at` is older than the window,
/// in `ORDER BY dispatched_at LIMIT batch_size`, and then deletes that exact
/// generation. The index therefore leads with the status it filters on and
/// carries the column it orders by, so the prune reads the oldest delivered
/// rows from one ordered range instead of sorting the whole delivered history —
/// which is the largest generation of the table.
///
/// The platform migrator invokes this helper as an append-only migration, while
/// standalone owner/test schemas obtain the same index through
/// [`SysEventsMigration`].
pub async fn create_sys_events_retention_index(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    manager
        .create_index(
            Index::create()
                .if_not_exists()
                .name("idx_sys_events_dispatched_at")
                .table(SysEvents::Table)
                .col(SysEvents::Status)
                .col(SysEvents::DispatchedAt)
                .to_owned(),
        )
        .await?;
    Ok(())
}

/// Drops the retention index created by [`create_sys_events_retention_index`].
pub async fn drop_sys_events_retention_index(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    manager
        .drop_index(
            Index::drop()
                .if_exists()
                .name("idx_sys_events_dispatched_at")
                .table(SysEvents::Table)
                .to_owned(),
        )
        .await?;
    Ok(())
}

/// Adds the denormalised `tenant_id` projection column to `sys_events` and
/// backfills it from the canonical payload.
///
/// The column exists in the fresh table shape, so this helper is a no-op
/// there; deployments created before it gain the column through the
/// append-only platform migration. The backfill prefers the canonical
/// top-level tenant and falls back to the legacy nested shape; only
/// well-formed UUID strings are copied, anything else stays `NULL` and is
/// reported by the operator queries as platform scope. The backfill is
/// PostgreSQL SQL: the platform runs PostgreSQL, while SQLite schemas are
/// always created fresh through [`create_sys_events_schema`].
pub async fn add_sys_events_tenant_column(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    if !manager.has_column("sys_events", "tenant_id").await? {
        manager
            .alter_table(
                Table::alter()
                    .table(SysEvents::Table)
                    .add_column(ColumnDef::new(SysEvents::TenantId).uuid())
                    .to_owned(),
            )
            .await?;
    }

    if manager.get_database_backend() == DbBackend::Postgres {
        let db = manager.get_connection();
        db.execute_raw(Statement::from_string(
            DbBackend::Postgres,
            r#"
UPDATE sys_events
SET tenant_id = (
    CASE WHEN payload ? 'tenant_id' THEN payload->>'tenant_id'
         ELSE payload->'event'->>'tenant_id' END
)::uuid
WHERE tenant_id IS NULL
  AND (CASE WHEN payload ? 'tenant_id' THEN payload->>'tenant_id'
            ELSE payload->'event'->>'tenant_id' END)
      ~ '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$'
  AND (CASE WHEN payload ? 'tenant_id' THEN payload->>'tenant_id'
            ELSE payload->'event'->>'tenant_id' END) <> '00000000-0000-0000-0000-000000000000'
  -- Reapplying standalone schema setup must not rewrite immutable history.
  AND NOT EXISTS (SELECT 1 FROM pg_trigger
      WHERE tgrelid = 'sys_events'::regclass AND tgname = 'outbox_event_envelope_guard')
"#
            .to_string(),
        ))
        .await?;
    }
    Ok(())
}

/// Drops the `tenant_id` projection column during an append-only rollback.
pub async fn drop_sys_events_tenant_column(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    drop_sys_events_tenant_index(manager).await?;
    if manager.has_column("sys_events", "tenant_id").await? {
        manager
            .alter_table(
                Table::alter()
                    .table(SysEvents::Table)
                    .drop_column(SysEvents::TenantId)
                    .to_owned(),
            )
            .await?;
    }
    Ok(())
}

/// Creates the index tenant-scoped operator reads (`admin_events`, module
/// admin counters) run against: tenant first, then the status filter they
/// always carry, in claim order.
pub async fn create_sys_events_tenant_index(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    manager
        .create_index(
            Index::create()
                .if_not_exists()
                .name("idx_sys_events_tenant_status_created_at")
                .table(SysEvents::Table)
                .col(SysEvents::TenantId)
                .col(SysEvents::Status)
                .col(SysEvents::CreatedAt)
                .to_owned(),
        )
        .await?;
    Ok(())
}

/// Drops the tenant operator-read index.
pub async fn drop_sys_events_tenant_index(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    manager
        .drop_index(
            Index::drop()
                .if_exists()
                .name("idx_sys_events_tenant_status_created_at")
                .table(SysEvents::Table)
                .to_owned(),
        )
        .await
}

/// Integrity constraints the entity model assumes but a bare column list
/// cannot express: a closed status set, a non-negative retry counter, a
/// claim that is always a (worker, timestamp) pair, and a dispatched row
/// that always knows when it was delivered.
///
/// PostgreSQL only: SQLite cannot add CHECK constraints to an existing
/// table, and its schemas are test fixtures created fresh. Constraints are
/// added `NOT VALID` so a deployment with pre-existing drift is not broken
/// mid-upgrade; they bind every new write immediately, and operators can
/// `VALIDATE CONSTRAINT` after cleaning historical rows.
pub async fn add_sys_events_integrity_checks(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    if manager.get_database_backend() != DbBackend::Postgres {
        return Ok(());
    }
    let db = manager.get_connection();
    for (name, check) in [
        (
            "chk_sys_events_status",
            "status IN ('pending', 'dispatched', 'failed')",
        ),
        ("chk_sys_events_retry_count", "retry_count >= 0"),
        (
            "chk_sys_events_claim_pair",
            "(claimed_by IS NULL) = (claimed_at IS NULL)",
        ),
        (
            "chk_sys_events_dispatched_at",
            "status <> 'dispatched' OR dispatched_at IS NOT NULL",
        ),
    ] {
        // A duplicate DDL error otherwise poisons the enclosing transaction.
        db.execute_unprepared(&format!(
            "DO $outbox_integrity$
             BEGIN
                 ALTER TABLE sys_events ADD CONSTRAINT {name} CHECK ({check}) NOT VALID;
             EXCEPTION WHEN duplicate_object THEN NULL;
             END;
             $outbox_integrity$"
        ))
        .await?;
    }
    Ok(())
}

/// Drops the integrity constraints added by [`add_sys_events_integrity_checks`].
pub async fn drop_sys_events_integrity_checks(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    if manager.get_database_backend() != DbBackend::Postgres {
        return Ok(());
    }
    let db = manager.get_connection();
    for name in [
        "chk_sys_events_status",
        "chk_sys_events_retry_count",
        "chk_sys_events_claim_pair",
        "chk_sys_events_dispatched_at",
    ] {
        db.execute_raw(Statement::from_string(
            DbBackend::Postgres,
            format!("ALTER TABLE sys_events DROP CONSTRAINT IF EXISTS {name}"),
        ))
        .await?;
    }
    Ok(())
}

/// Restores the two pre-claim-index indexes during an append-only rollback.
///
/// `idx_sys_events_pending_next_attempt (status, next_attempt_at)` and
/// `idx_sys_events_claimed_at (claimed_at)` were created before the relay claim
/// had an index for the order it uses. Neither serves the claim read — the
/// liveness columns are residual predicates of the `(status, created_at)`
/// range — and no other query filters on those columns, so they were pure write
/// amplification. The append-only platform migration
/// `m20261007_000016_drop_sys_events_superseded_indexes` drops them and calls
/// this helper from its `down`.
pub async fn create_sys_events_superseded_indexes(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    manager
        .create_index(
            Index::create()
                .if_not_exists()
                .name("idx_sys_events_pending_next_attempt")
                .table(SysEvents::Table)
                .col(SysEvents::Status)
                .col(SysEvents::NextAttemptAt)
                .to_owned(),
        )
        .await?;

    manager
        .create_index(
            Index::create()
                .if_not_exists()
                .name("idx_sys_events_claimed_at")
                .table(SysEvents::Table)
                .col(SysEvents::ClaimedAt)
                .to_owned(),
        )
        .await?;
    Ok(())
}

/// Drops the two indexes superseded by [`create_sys_events_claim_index`].
///
/// Both drops are `if_exists`: a fresh schema never creates the pair, while a
/// schema that predates the claim index still carries it.
pub async fn drop_sys_events_superseded_indexes(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    for index in [
        "idx_sys_events_pending_next_attempt",
        "idx_sys_events_claimed_at",
    ] {
        manager
            .drop_index(
                Index::drop()
                    .if_exists()
                    .name(index)
                    .table(SysEvents::Table)
                    .to_owned(),
            )
            .await?;
    }
    Ok(())
}

/// Creates the generic durable-consumer registration and acknowledgement schema.
pub async fn create_sys_event_consumer_tables(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    manager
        .create_table(
            Table::create()
                .table(SysEventConsumers::Table)
                .if_not_exists()
                .col(
                    ColumnDef::new(SysEventConsumers::EventType)
                        .string_len(255)
                        .not_null(),
                )
                .col(
                    ColumnDef::new(SysEventConsumers::ConsumerKey)
                        .string_len(128)
                        .not_null(),
                )
                .col(
                    ColumnDef::new(SysEventConsumers::CreatedAt)
                        .timestamp_with_time_zone()
                        .not_null()
                        .default(Expr::current_timestamp()),
                )
                .primary_key(
                    Index::create()
                        .col(SysEventConsumers::EventType)
                        .col(SysEventConsumers::ConsumerKey),
                )
                .to_owned(),
        )
        .await?;

    manager
        .create_table(
            Table::create()
                .table(SysEventConsumerReceipts::Table)
                .if_not_exists()
                .col(
                    ColumnDef::new(SysEventConsumerReceipts::OutboxEventId)
                        .uuid()
                        .not_null(),
                )
                .col(
                    ColumnDef::new(SysEventConsumerReceipts::ConsumerKey)
                        .string_len(128)
                        .not_null(),
                )
                .col(
                    ColumnDef::new(SysEventConsumerReceipts::EventType)
                        .string_len(255)
                        .not_null(),
                )
                .col(
                    ColumnDef::new(SysEventConsumerReceipts::AcknowledgedAt)
                        .timestamp_with_time_zone()
                        .not_null()
                        .default(Expr::current_timestamp()),
                )
                .primary_key(
                    Index::create()
                        .col(SysEventConsumerReceipts::OutboxEventId)
                        .col(SysEventConsumerReceipts::ConsumerKey),
                )
                .foreign_key(
                    ForeignKey::create()
                        .name("fk_sys_event_consumer_receipts_event")
                        .from(
                            SysEventConsumerReceipts::Table,
                            SysEventConsumerReceipts::OutboxEventId,
                        )
                        .to(SysEvents::Table, SysEvents::Id)
                        .on_delete(ForeignKeyAction::Cascade),
                )
                .to_owned(),
        )
        .await?;

    manager
        .create_index(
            Index::create()
                .if_not_exists()
                .name("idx_sys_event_consumers_consumer_key")
                .table(SysEventConsumers::Table)
                .col(SysEventConsumers::ConsumerKey)
                .to_owned(),
        )
        .await?;
    manager
        .create_index(
            Index::create()
                .if_not_exists()
                .name("idx_sys_event_consumer_receipts_consumer_key")
                .table(SysEventConsumerReceipts::Table)
                .col(SysEventConsumerReceipts::ConsumerKey)
                .col(SysEventConsumerReceipts::OutboxEventId)
                .to_owned(),
        )
        .await?;
    Ok(())
}

/// Drops the generic durable-consumer schema during rollback.
pub async fn drop_sys_event_consumer_tables(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    drop_outbox_consumer_receipt_integrity(manager).await?;
    manager
        .drop_table(
            Table::drop()
                .table(SysEventConsumerReceipts::Table)
                .if_exists()
                .to_owned(),
        )
        .await?;
    manager
        .drop_table(
            Table::drop()
                .table(SysEventConsumers::Table)
                .if_exists()
                .to_owned(),
        )
        .await
}

/// Creates the schema owned by the generic durable owner-operation receipt
/// primitive. The platform migrator invokes this helper as an append-only
/// migration, while standalone owner/test schemas obtain the same invariant
/// through [`SysEventsMigration`].
pub async fn create_owner_operation_receipts_table(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    manager
        .create_table(
            Table::create()
                .table(OwnerOperationReceipts::Table)
                .if_not_exists()
                .col(
                    ColumnDef::new(OwnerOperationReceipts::Id)
                        .uuid()
                        .not_null()
                        .primary_key(),
                )
                .col(ColumnDef::new(OwnerOperationReceipts::TenantId).uuid())
                .col(
                    ColumnDef::new(OwnerOperationReceipts::ScopeKey)
                        .string_len(191)
                        .not_null(),
                )
                .col(
                    ColumnDef::new(OwnerOperationReceipts::OwnerSlug)
                        .string_len(191)
                        .not_null(),
                )
                .col(
                    ColumnDef::new(OwnerOperationReceipts::IdempotencyKey)
                        .string_len(191)
                        .not_null(),
                )
                .col(
                    ColumnDef::new(OwnerOperationReceipts::Operation)
                        .string_len(191)
                        .not_null(),
                )
                .col(
                    ColumnDef::new(OwnerOperationReceipts::RequestHash)
                        .string_len(64)
                        .not_null(),
                )
                .col(
                    ColumnDef::new(OwnerOperationReceipts::LeaseToken)
                        .uuid()
                        .not_null(),
                )
                .col(
                    ColumnDef::new(OwnerOperationReceipts::Status)
                        .string_len(32)
                        .not_null(),
                )
                .col(ColumnDef::new(OwnerOperationReceipts::ResponseJson).json_binary())
                .col(ColumnDef::new(OwnerOperationReceipts::ErrorJson).json_binary())
                .col(
                    ColumnDef::new(OwnerOperationReceipts::CreatedAt)
                        .timestamp_with_time_zone()
                        .not_null(),
                )
                .col(
                    ColumnDef::new(OwnerOperationReceipts::UpdatedAt)
                        .timestamp_with_time_zone()
                        .not_null(),
                )
                .col(ColumnDef::new(OwnerOperationReceipts::CompletedAt).timestamp_with_time_zone())
                .to_owned(),
        )
        .await?;

    manager
        .create_index(
            Index::create()
                .if_not_exists()
                .name("uidx_owner_operation_receipts_scope_owner_key")
                .table(OwnerOperationReceipts::Table)
                .col(OwnerOperationReceipts::ScopeKey)
                .col(OwnerOperationReceipts::OwnerSlug)
                .col(OwnerOperationReceipts::IdempotencyKey)
                .unique()
                .to_owned(),
        )
        .await
}

/// Drops the owner-operation receipt schema during a full migration rollback.
pub async fn drop_owner_operation_receipts_table(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    manager
        .drop_table(
            Table::drop()
                .table(OwnerOperationReceipts::Table)
                .if_exists()
                .to_owned(),
        )
        .await
}

#[derive(DeriveIden)]
enum SysEvents {
    Table,
    Id,
    TenantId,
    EventType,
    SchemaVersion,
    Payload,
    Status,
    RetryCount,
    NextAttemptAt,
    LastError,
    ClaimedBy,
    ClaimedAt,
    CreatedAt,
    DispatchedAt,
}

#[derive(DeriveIden)]
enum SysEventConsumers {
    Table,
    EventType,
    ConsumerKey,
    CreatedAt,
}

#[derive(DeriveIden)]
enum SysEventConsumerReceipts {
    Table,
    OutboxEventId,
    ConsumerKey,
    EventType,
    AcknowledgedAt,
}

#[derive(DeriveIden)]
enum OwnerOperationReceipts {
    Table,
    Id,
    TenantId,
    ScopeKey,
    OwnerSlug,
    IdempotencyKey,
    Operation,
    RequestHash,
    LeaseToken,
    Status,
    ResponseJson,
    ErrorJson,
    CreatedAt,
    UpdatedAt,
    CompletedAt,
}

/// Append-only owner schema for the durable temporal authority. Do not reset
/// a previously initialized floor when applying this idempotent helper.
pub async fn create_outbox_temporal_clock(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    if manager.has_table("outbox_temporal_clock").await? {
        return Ok(());
    }
    let connection = manager.get_connection();
    connection.execute_unprepared(
        "CREATE TABLE IF NOT EXISTS outbox_temporal_clock (id INTEGER PRIMARY KEY CHECK (id = 1), high_water_ms BIGINT NOT NULL CHECK (high_water_ms >= 0))",
    ).await?;
    connection.execute_unprepared(
        "INSERT INTO outbox_temporal_clock (id, high_water_ms) VALUES (1, 0) ON CONFLICT (id) DO NOTHING",
    ).await?;
    Ok(())
}

pub async fn drop_outbox_temporal_clock(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    if manager.has_table("outbox_temporal_clock").await? {
        drop_outbox_temporal_clock_integrity(manager).await?;
    }
    manager
        .get_connection()
        .execute_unprepared("DROP TABLE IF EXISTS outbox_temporal_clock")
        .await?;
    Ok(())
}

// Module-local append-only upgrade for already initialized standalone schemas.
#[derive(DeriveMigrationName)]
pub struct OutboxTemporalClockMigration;

#[async_trait::async_trait]
impl MigrationTrait for OutboxTemporalClockMigration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        create_outbox_temporal_clock(manager).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        drop_outbox_temporal_clock(manager).await
    }
}

/// A single deployment policy serializes claim reservation and live refresh.
/// The canonical execution permits remain the pending event claim columns.
pub async fn create_outbox_execution_policy(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let db = manager.get_connection();
    if !manager.has_table("outbox_execution_policy").await? {
        db.execute_unprepared(
            "CREATE TABLE outbox_execution_policy (id INTEGER PRIMARY KEY CHECK (id = 1), max_in_flight BIGINT NOT NULL CHECK (max_in_flight BETWEEN 1 AND 1024), claim_ttl_ms BIGINT CHECK (claim_ttl_ms BETWEEN 2 AND 315360000000))",
        ).await?;
        db.execute_unprepared(
            "INSERT INTO outbox_execution_policy (id, max_in_flight, claim_ttl_ms) VALUES (1, 8, NULL)",
        ).await?;
    }
    db.execute_unprepared(
        "CREATE INDEX IF NOT EXISTS idx_sys_events_execution_claims ON sys_events (status, claimed_at) WHERE claimed_at IS NOT NULL",
    ).await?;
    Ok(())
}

pub async fn drop_outbox_execution_policy(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    if manager.has_table("outbox_execution_policy").await? {
        drop_outbox_retry_policy_integrity(manager).await?;
        drop_outbox_execution_policy_integrity(manager).await?;
    }
    let db = manager.get_connection();
    db.execute_unprepared("DROP INDEX IF EXISTS idx_sys_events_execution_claims")
        .await?;
    db.execute_unprepared("DROP TABLE IF EXISTS outbox_execution_policy")
        .await?;
    Ok(())
}

#[derive(DeriveMigrationName)]
pub struct OutboxExecutionPolicyMigration;

#[async_trait::async_trait]
impl MigrationTrait for OutboxExecutionPolicyMigration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        create_outbox_execution_policy(manager).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        drop_outbox_execution_policy(manager).await
    }
}

const POSTGRES_EXECUTION_POLICY_GUARD: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_execution_policy() RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE
    has_claims boolean;
BEGIN
    IF TG_OP <> 'UPDATE' THEN
        RAISE EXCEPTION 'outbox execution policy singleton cannot be inserted or removed' USING ERRCODE = '23514';
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id OR NEW.id <> 1
       OR (OLD.claim_ttl_ms IS NOT NULL AND NEW.claim_ttl_ms IS NULL) THEN
        RAISE EXCEPTION 'outbox execution policy identity or TTL reset is forbidden' USING ERRCODE = '23514';
    END IF;
    IF NEW.max_in_flight IS NOT DISTINCT FROM OLD.max_in_flight
       AND NEW.claim_ttl_ms IS NOT DISTINCT FROM OLD.claim_ttl_ms THEN
        RETURN NEW;
    END IF;
    -- Every acquisition of a claim takes and writes this singleton first
    -- (raw SQL takes it NOWAIT in the event trigger). Reconfiguration is
    -- conservative: even an expired claim can represent an ambiguous effect.
    EXECUTE format('SELECT EXISTS (SELECT 1 FROM %I.sys_events WHERE claimed_by IS NOT NULL OR claimed_at IS NOT NULL)', TG_TABLE_SCHEMA)
        INTO has_claims;
    IF has_claims THEN
        RAISE EXCEPTION 'outbox execution policy change requires drained claims' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $$
"#;
const POSTGRES_EXECUTION_CLAIM_GUARD: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_execution_claim() RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE
    capacity bigint;
    ttl bigint;
    cutoff timestamptz;
    active_count bigint;
BEGIN
    IF NEW.claimed_at IS NULL AND NEW.claimed_by IS NULL THEN
        RETURN NEW;
    END IF;
    IF NEW.claimed_at IS NULL OR NEW.claimed_by IS NULL
       OR btrim(NEW.claimed_by) = '' OR NEW.status <> 'pending' THEN
        RAISE EXCEPTION 'invalid outbox execution claim' USING ERRCODE = '23514';
    END IF;
    IF TG_OP = 'UPDATE' THEN
        IF NEW.id IS NOT DISTINCT FROM OLD.id
           AND NEW.status IS NOT DISTINCT FROM OLD.status
           AND NEW.claimed_by IS NOT DISTINCT FROM OLD.claimed_by
           AND NEW.claimed_at IS NOT DISTINCT FROM OLD.claimed_at THEN
            RETURN NEW;
        END IF;
    END IF;
    -- A raw SQL writer can already hold the event row. Never wait for the
    -- earlier singleton in that lock order. Writing the singleton also makes
    -- stale repeatable-read claim snapshots fail with a serialization error.
    EXECUTE format('LOCK TABLE %I.outbox_execution_policy IN ROW EXCLUSIVE MODE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format('SELECT max_in_flight, claim_ttl_ms FROM %I.outbox_execution_policy WHERE id = 1 FOR UPDATE NOWAIT', TG_TABLE_SCHEMA)
        INTO capacity, ttl;
    IF capacity IS NULL OR ttl IS NULL THEN
        RAISE EXCEPTION 'outbox execution policy is missing or unbound' USING ERRCODE = '23514';
    END IF;
    EXECUTE format('UPDATE %I.outbox_execution_policy SET max_in_flight = max_in_flight WHERE id = 1', TG_TABLE_SCHEMA);
    cutoff := clock_timestamp() - ttl * interval '1 millisecond';
    IF NEW.claimed_at > cutoff THEN
        EXECUTE format('SELECT COUNT(*) FROM %I.sys_events WHERE status = ''pending'' AND claimed_at > $1 AND id <> $2', TG_TABLE_SCHEMA)
            INTO active_count USING cutoff, NEW.id;
        IF active_count >= capacity THEN
            RAISE EXCEPTION 'outbox execution capacity exhausted' USING ERRCODE = '23514';
        END IF;
    END IF;
    RETURN NEW;
END $$
"#;
const SQLITE_EXECUTION_POLICY_GUARD: &str = r#"
CREATE TRIGGER outbox_execution_policy_guard
BEFORE UPDATE ON outbox_execution_policy
WHEN NEW.id IS NOT OLD.id OR NEW.id <> 1
 OR typeof(NEW.max_in_flight) <> 'integer'
 OR (NEW.claim_ttl_ms IS NOT NULL AND typeof(NEW.claim_ttl_ms) <> 'integer')
 OR (OLD.claim_ttl_ms IS NOT NULL AND NEW.claim_ttl_ms IS NULL)
 OR ((NEW.max_in_flight IS NOT OLD.max_in_flight OR NEW.claim_ttl_ms IS NOT OLD.claim_ttl_ms)
     AND EXISTS (SELECT 1 FROM sys_events WHERE claimed_by IS NOT NULL OR claimed_at IS NOT NULL))
BEGIN SELECT RAISE(ABORT, 'invalid or undrained outbox execution policy change'); END
"#;
const SQLITE_EXECUTION_CLAIM_INSERT: &str = r#"
CREATE TRIGGER outbox_execution_claim_insert
BEFORE INSERT ON sys_events
WHEN NEW.claimed_at IS NOT NULL OR NEW.claimed_by IS NOT NULL
BEGIN
    SELECT CASE WHEN NEW.claimed_at IS NULL OR NEW.claimed_by IS NULL
        OR trim(NEW.claimed_by) = '' OR NEW.status <> 'pending'
        OR julianday(NEW.claimed_at) IS NULL
        THEN RAISE(ABORT, 'invalid outbox execution claim') END;
    SELECT CASE WHEN NOT EXISTS (
        SELECT 1 FROM outbox_execution_policy WHERE id = 1 AND claim_ttl_ms IS NOT NULL
    ) THEN RAISE(ABORT, 'outbox execution policy is missing or unbound') END;
    SELECT CASE WHEN EXISTS (
        SELECT 1 FROM outbox_execution_policy AS policy
        WHERE policy.id = 1
          AND CAST(ROUND((julianday(NEW.claimed_at) - 2440587.5) * 86400000) AS INTEGER)
              > CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER) - policy.claim_ttl_ms
          AND (SELECT COUNT(*) FROM sys_events
               WHERE status = 'pending' AND id <> NEW.id
                 AND CAST(ROUND((julianday(claimed_at) - 2440587.5) * 86400000) AS INTEGER)
                     > CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER) - policy.claim_ttl_ms
          ) >= policy.max_in_flight
    ) THEN RAISE(ABORT, 'outbox execution capacity exhausted') END;
END
"#;
const SQLITE_EXECUTION_CLAIM_UPDATE: &str = r#"
CREATE TRIGGER outbox_execution_claim_update
BEFORE UPDATE OF id, status, claimed_at, claimed_by ON sys_events
WHEN NEW.claimed_at IS NOT NULL OR NEW.claimed_by IS NOT NULL
BEGIN
    SELECT CASE WHEN NEW.claimed_at IS NULL OR NEW.claimed_by IS NULL
        OR trim(NEW.claimed_by) = '' OR NEW.status <> 'pending'
        OR julianday(NEW.claimed_at) IS NULL
        THEN RAISE(ABORT, 'invalid outbox execution claim') END;
    SELECT CASE WHEN NOT EXISTS (
        SELECT 1 FROM outbox_execution_policy WHERE id = 1 AND claim_ttl_ms IS NOT NULL
    ) THEN RAISE(ABORT, 'outbox execution policy is missing or unbound') END;
    SELECT CASE WHEN EXISTS (
        SELECT 1 FROM outbox_execution_policy AS policy
        WHERE policy.id = 1
          AND CAST(ROUND((julianday(NEW.claimed_at) - 2440587.5) * 86400000) AS INTEGER)
              > CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER) - policy.claim_ttl_ms
          AND (SELECT COUNT(*) FROM sys_events
               WHERE status = 'pending' AND id <> NEW.id
                 AND CAST(ROUND((julianday(claimed_at) - 2440587.5) * 86400000) AS INTEGER)
                     > CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER) - policy.claim_ttl_ms
          ) >= policy.max_in_flight
    ) THEN RAISE(ABORT, 'outbox execution capacity exhausted') END;
END
"#;

/// Install execution-policy integrity on an already provisioned schema.
/// Run during a drained, transactional migration; never infer that an expired
/// claim means the external publication has stopped.
pub async fn create_outbox_execution_policy_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let nested = SchemaManager::new(&txn);
    install_execution_policy_integrity(&nested).await?;
    txn.commit().await
}

async fn install_execution_policy_integrity(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let db = manager.get_connection();
    let backend = manager.get_database_backend();
    let integer_guard = match backend {
        DbBackend::Postgres => {
            db.execute_unprepared("LOCK TABLE outbox_execution_policy IN ACCESS EXCLUSIVE MODE")
                .await?;
            db.execute_unprepared("LOCK TABLE sys_events IN SHARE ROW EXCLUSIVE MODE NOWAIT")
                .await?;
            ""
        }
        DbBackend::Sqlite => {
            db.execute_unprepared(
                "UPDATE outbox_execution_policy SET max_in_flight = max_in_flight WHERE id = 1",
            )
            .await?;
            " AND typeof(max_in_flight) = 'integer' AND (claim_ttl_ms IS NULL OR typeof(claim_ttl_ms) = 'integer')"
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox execution policy backend".into(),
            ));
        }
    };
    let row = db.query_one_raw(Statement::from_string(backend, format!(
        "SELECT COUNT(*) AS total, COUNT(CASE WHEN id = 1 AND max_in_flight BETWEEN 1 AND 1024 AND (claim_ttl_ms IS NULL OR claim_ttl_ms BETWEEN 2 AND 315360000000){integer_guard} THEN 1 END) AS valid FROM outbox_execution_policy"
    ))).await?.ok_or_else(|| DbErr::Migration("outbox execution policy validation unavailable".into()))?;
    if row.try_get::<i64>("", "total")? != 1 || row.try_get::<i64>("", "valid")? != 1 {
        return Err(DbErr::Migration(
            "invalid outbox execution policy singleton; offline recovery required".into(),
        ));
    }
    if db.query_one_raw(Statement::from_string(backend,
        "SELECT 1 FROM sys_events WHERE claimed_by IS NOT NULL OR claimed_at IS NOT NULL LIMIT 1",
    )).await?.is_some() {
        return Err(DbErr::Migration("drain and reconcile all outbox claims before installing execution integrity".into()));
    }
    drop_outbox_execution_policy_integrity(manager).await?;
    let statements: &[&str] = match backend {
        DbBackend::Postgres => &[
            POSTGRES_EXECUTION_POLICY_GUARD,
            POSTGRES_EXECUTION_CLAIM_GUARD,
            "CREATE TRIGGER outbox_execution_policy_guard BEFORE INSERT OR UPDATE OR DELETE ON outbox_execution_policy FOR EACH ROW EXECUTE FUNCTION outbox_guard_execution_policy()",
            "CREATE TRIGGER outbox_execution_policy_no_truncate BEFORE TRUNCATE ON outbox_execution_policy FOR EACH STATEMENT EXECUTE FUNCTION outbox_guard_execution_policy()",
            "CREATE TRIGGER outbox_execution_claim_guard BEFORE INSERT OR UPDATE OF id, status, claimed_by, claimed_at ON sys_events FOR EACH ROW EXECUTE FUNCTION outbox_guard_execution_claim()",
        ],
        DbBackend::Sqlite => &[
            "CREATE TRIGGER outbox_execution_policy_no_insert BEFORE INSERT ON outbox_execution_policy BEGIN SELECT RAISE(ABORT, 'outbox execution policy singleton cannot be inserted'); END",
            "CREATE TRIGGER outbox_execution_policy_no_delete BEFORE DELETE ON outbox_execution_policy BEGIN SELECT RAISE(ABORT, 'outbox execution policy singleton cannot be removed'); END",
            SQLITE_EXECUTION_POLICY_GUARD,
            SQLITE_EXECUTION_CLAIM_INSERT,
            SQLITE_EXECUTION_CLAIM_UPDATE,
        ],
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox execution policy backend".into(),
            ));
        }
    };
    for sql in statements {
        db.execute_unprepared(sql).await?;
    }
    Ok(())
}

pub async fn drop_outbox_execution_policy_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    let db = manager.get_connection();
    let statements: &[&str] = match manager.get_database_backend() {
        DbBackend::Postgres => &[
            "DROP TRIGGER IF EXISTS outbox_execution_claim_guard ON sys_events",
            "DROP TRIGGER IF EXISTS outbox_execution_policy_guard ON outbox_execution_policy",
            "DROP TRIGGER IF EXISTS outbox_execution_policy_no_truncate ON outbox_execution_policy",
            "DROP FUNCTION IF EXISTS outbox_guard_execution_claim()",
            "DROP FUNCTION IF EXISTS outbox_guard_execution_policy()",
        ],
        DbBackend::Sqlite => &[
            "DROP TRIGGER IF EXISTS outbox_execution_claim_insert",
            "DROP TRIGGER IF EXISTS outbox_execution_claim_update",
            "DROP TRIGGER IF EXISTS outbox_execution_policy_no_insert",
            "DROP TRIGGER IF EXISTS outbox_execution_policy_no_delete",
            "DROP TRIGGER IF EXISTS outbox_execution_policy_guard",
        ],
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox execution policy backend".into(),
            ));
        }
    };
    for sql in statements {
        db.execute_unprepared(sql).await?;
    }
    Ok(())
}

#[derive(DeriveMigrationName)]
pub struct OutboxExecutionPolicyIntegrityMigration;

#[async_trait::async_trait]
impl MigrationTrait for OutboxExecutionPolicyIntegrityMigration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        create_outbox_execution_policy_integrity(manager).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        drop_outbox_execution_policy_integrity(manager).await
    }
}

const POSTGRES_RETRY_POLICY_GUARD: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_retry_policy() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE has_claims boolean;
BEGIN
    IF NEW.retry_max_attempts IS NOT DISTINCT FROM OLD.retry_max_attempts
       AND NEW.retry_backoff_base_ms IS NOT DISTINCT FROM OLD.retry_backoff_base_ms
       AND NEW.retry_backoff_max_ms IS NOT DISTINCT FROM OLD.retry_backoff_max_ms THEN
        RETURN NEW;
    END IF;
    IF NEW.retry_max_attempts IS NULL OR NEW.retry_backoff_base_ms IS NULL
       OR NEW.retry_backoff_max_ms IS NULL
       OR NEW.retry_max_attempts NOT BETWEEN 1 AND 2147483647
       OR NEW.retry_backoff_base_ms NOT BETWEEN 1 AND 315360000000
       OR NEW.retry_backoff_max_ms NOT BETWEEN NEW.retry_backoff_base_ms AND 315360000000 THEN
        RAISE EXCEPTION 'invalid or reset outbox retry policy' USING ERRCODE = '23514';
    END IF;
    -- Claim admission serializes on the same policy row.
    EXECUTE format('SELECT EXISTS (SELECT 1 FROM %I.sys_events WHERE claimed_by IS NOT NULL OR claimed_at IS NOT NULL)', TG_TABLE_SCHEMA)
        INTO has_claims;
    IF has_claims THEN
        RAISE EXCEPTION 'outbox retry policy change requires drained claims' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $body$;
"#;

const SQLITE_RETRY_POLICY_GUARD: &str = r#"
CREATE TRIGGER outbox_retry_policy_guard BEFORE UPDATE ON outbox_execution_policy
WHEN (NEW.retry_max_attempts IS NOT OLD.retry_max_attempts
      OR NEW.retry_backoff_base_ms IS NOT OLD.retry_backoff_base_ms
      OR NEW.retry_backoff_max_ms IS NOT OLD.retry_backoff_max_ms)
 AND (typeof(NEW.retry_max_attempts) <> 'integer'
      OR typeof(NEW.retry_backoff_base_ms) <> 'integer'
      OR typeof(NEW.retry_backoff_max_ms) <> 'integer'
      OR NEW.retry_max_attempts NOT BETWEEN 1 AND 2147483647
      OR NEW.retry_backoff_base_ms NOT BETWEEN 1 AND 315360000000
      OR NEW.retry_backoff_max_ms NOT BETWEEN NEW.retry_backoff_base_ms AND 315360000000
      OR EXISTS (SELECT 1 FROM sys_events WHERE claimed_by IS NOT NULL OR claimed_at IS NOT NULL))
BEGIN SELECT RAISE(ABORT, 'invalid or undrained outbox retry policy change'); END;
"#;

/// Extend the existing execution singleton rather than introduce a second
/// global lock. Leave upgraded policy unbound until the first new relay
/// presents its complete settings. Migration and reconfiguration are offline.
pub async fn create_outbox_retry_policy_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let nested = SchemaManager::new(&txn);
    let backend = nested.get_database_backend();
    match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared("LOCK TABLE outbox_execution_policy IN ACCESS EXCLUSIVE MODE")
                .await?;
            txn.execute_unprepared("LOCK TABLE sys_events IN SHARE ROW EXCLUSIVE MODE NOWAIT")
                .await?;
        }
        DbBackend::Sqlite => {
            txn.execute_unprepared(
                "UPDATE outbox_execution_policy SET max_in_flight = max_in_flight WHERE 1 = 0",
            )
            .await?;
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox retry policy backend".into(),
            ));
        }
    }
    let claims = txn.query_one_raw(Statement::from_string(backend,
        "SELECT COUNT(*) AS total FROM sys_events WHERE claimed_by IS NOT NULL OR claimed_at IS NOT NULL",
    )).await?.ok_or_else(|| DbErr::Migration("outbox retry policy claim check unavailable".into()))?;
    if claims.try_get::<i64>("", "total")? != 0 {
        return Err(DbErr::Migration(
            "outbox retry policy migration requires drained claims".into(),
        ));
    }
    let columns = [
        "retry_max_attempts",
        "retry_backoff_base_ms",
        "retry_backoff_max_ms",
    ];
    let mut existing = 0;
    for column in columns {
        if nested.has_column("outbox_execution_policy", column).await? {
            existing += 1;
        }
    }
    if existing == 0 {
        for column in columns {
            txn.execute_unprepared(&format!(
                "ALTER TABLE outbox_execution_policy ADD COLUMN {column} BIGINT"
            ))
            .await?;
        }
    } else if existing != columns.len() {
        return Err(DbErr::Migration(
            "partial outbox retry policy schema; offline recovery required".into(),
        ));
    }
    let integer_guard = if backend == DbBackend::Sqlite {
        " AND typeof(retry_max_attempts) = 'integer' AND typeof(retry_backoff_base_ms) = 'integer' AND typeof(retry_backoff_max_ms) = 'integer'"
    } else {
        ""
    };
    let row = txn.query_one_raw(Statement::from_string(backend, format!(
        "SELECT COUNT(*) AS total, COUNT(CASE WHEN id = 1 AND ((retry_max_attempts IS NULL AND retry_backoff_base_ms IS NULL AND retry_backoff_max_ms IS NULL) OR (retry_max_attempts BETWEEN 1 AND 2147483647 AND retry_backoff_base_ms BETWEEN 1 AND 315360000000 AND retry_backoff_max_ms BETWEEN retry_backoff_base_ms AND 315360000000{integer_guard})) THEN 1 END) AS valid FROM outbox_execution_policy"
    ))).await?.ok_or_else(|| DbErr::Migration("outbox retry policy validation unavailable".into()))?;
    if row.try_get::<i64>("", "total")? != 1 || row.try_get::<i64>("", "valid")? != 1 {
        return Err(DbErr::Migration(
            "invalid outbox retry policy; offline recovery required".into(),
        ));
    }
    drop_outbox_retry_policy_integrity(&nested).await?;
    match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared(POSTGRES_RETRY_POLICY_GUARD).await?;
            txn.execute_unprepared("CREATE TRIGGER outbox_retry_policy_guard BEFORE UPDATE ON outbox_execution_policy FOR EACH ROW EXECUTE FUNCTION outbox_guard_retry_policy()").await?;
        }
        DbBackend::Sqlite => {
            txn.execute_unprepared(SQLITE_RETRY_POLICY_GUARD).await?;
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox retry policy backend".into(),
            ));
        }
    }
    txn.commit().await
}

async fn drop_outbox_retry_policy_integrity(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let db = manager.get_connection();
    match manager.get_database_backend() {
        DbBackend::Postgres => {
            db.execute_unprepared(
                "DROP TRIGGER IF EXISTS outbox_retry_policy_guard ON outbox_execution_policy",
            )
            .await?;
            db.execute_unprepared("DROP FUNCTION IF EXISTS outbox_guard_retry_policy()")
                .await?;
        }
        DbBackend::Sqlite => {
            db.execute_unprepared("DROP TRIGGER IF EXISTS outbox_retry_policy_guard")
                .await?;
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox retry policy backend".into(),
            ));
        }
    }
    Ok(())
}

const POSTGRES_TEMPORAL_CLOCK_GUARD: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_temporal_clock() RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP <> 'UPDATE' THEN
        RAISE EXCEPTION 'outbox temporal clock singleton cannot be inserted or removed' USING ERRCODE = '23514';
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id OR NEW.id <> 1
       OR NEW.high_water_ms < OLD.high_water_ms THEN
        RAISE EXCEPTION 'outbox temporal clock identity or floor regression is forbidden' USING ERRCODE = '23514';
    END IF;
    IF NEW.high_water_ms IS DISTINCT FROM OLD.high_water_ms
       AND NEW.high_water_ms > CAST(FLOOR(EXTRACT(EPOCH FROM clock_timestamp()) * 1000) AS BIGINT) THEN
        RAISE EXCEPTION 'outbox temporal clock cannot advance beyond SQL time' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $$;
"#;

const SQLITE_TEMPORAL_CLOCK_GUARD: &str = r#"
CREATE TRIGGER outbox_temporal_clock_guard
BEFORE UPDATE ON outbox_temporal_clock
WHEN NEW.id IS NOT OLD.id OR NEW.id <> 1
 OR typeof(NEW.high_water_ms) <> 'integer'
 OR NEW.high_water_ms < OLD.high_water_ms
 OR (NEW.high_water_ms IS NOT OLD.high_water_ms
     AND NEW.high_water_ms > CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER))
BEGIN SELECT RAISE(ABORT, 'invalid outbox temporal clock advance'); END
"#;

/// Install guards without resetting the baseline. A preexisting future
/// floor is preserved: observation fails closed until SQL time catches up.
pub async fn create_outbox_temporal_clock_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let nested = SchemaManager::new(&txn);
    install_temporal_clock_integrity(&nested).await?;
    txn.commit().await
}

async fn install_temporal_clock_integrity(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let db = manager.get_connection();
    let backend = manager.get_database_backend();
    let integer_guard = match backend {
        DbBackend::Postgres => {
            db.execute_unprepared("LOCK TABLE outbox_temporal_clock IN ACCESS EXCLUSIVE MODE")
                .await?;
            ""
        }
        DbBackend::Sqlite => {
            db.execute_unprepared(
                "UPDATE outbox_temporal_clock SET high_water_ms = high_water_ms WHERE id = 1",
            )
            .await?;
            " AND typeof(high_water_ms) = 'integer'"
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox temporal clock backend".into(),
            ));
        }
    };
    let row = db.query_one_raw(Statement::from_string(backend, format!(
        "SELECT COUNT(*) AS total, COUNT(CASE WHEN id = 1 AND high_water_ms >= 0{integer_guard} THEN 1 END) AS valid FROM outbox_temporal_clock"
    ))).await?.ok_or_else(|| DbErr::Migration("outbox temporal clock validation unavailable".into()))?;
    if row.try_get::<i64>("", "total")? != 1 || row.try_get::<i64>("", "valid")? != 1 {
        return Err(DbErr::Migration(
            "invalid outbox temporal clock singleton; offline recovery required".into(),
        ));
    }
    drop_outbox_temporal_clock_integrity(manager).await?;
    let statements: &[&str] = match backend {
        DbBackend::Postgres => &[
            POSTGRES_TEMPORAL_CLOCK_GUARD,
            "CREATE TRIGGER outbox_temporal_clock_guard BEFORE INSERT OR UPDATE OR DELETE ON outbox_temporal_clock FOR EACH ROW EXECUTE FUNCTION outbox_guard_temporal_clock()",
            "CREATE TRIGGER outbox_temporal_clock_no_truncate BEFORE TRUNCATE ON outbox_temporal_clock FOR EACH STATEMENT EXECUTE FUNCTION outbox_guard_temporal_clock()",
        ],
        DbBackend::Sqlite => &[
            "CREATE TRIGGER outbox_temporal_clock_no_insert BEFORE INSERT ON outbox_temporal_clock BEGIN SELECT RAISE(ABORT, 'outbox temporal clock singleton cannot be inserted'); END",
            "CREATE TRIGGER outbox_temporal_clock_no_delete BEFORE DELETE ON outbox_temporal_clock BEGIN SELECT RAISE(ABORT, 'outbox temporal clock singleton cannot be removed'); END",
            SQLITE_TEMPORAL_CLOCK_GUARD,
        ],
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox temporal clock backend".into(),
            ));
        }
    };
    for sql in statements {
        db.execute_unprepared(sql).await?;
    }
    Ok(())
}

pub async fn drop_outbox_temporal_clock_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    let db = manager.get_connection();
    let statements: &[&str] = match manager.get_database_backend() {
        DbBackend::Postgres => &[
            "DROP TRIGGER IF EXISTS outbox_temporal_clock_guard ON outbox_temporal_clock",
            "DROP TRIGGER IF EXISTS outbox_temporal_clock_no_truncate ON outbox_temporal_clock",
            "DROP FUNCTION IF EXISTS outbox_guard_temporal_clock()",
        ],
        DbBackend::Sqlite => &[
            "DROP TRIGGER IF EXISTS outbox_temporal_clock_guard",
            "DROP TRIGGER IF EXISTS outbox_temporal_clock_no_insert",
            "DROP TRIGGER IF EXISTS outbox_temporal_clock_no_delete",
        ],
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox temporal clock backend".into(),
            ));
        }
    };
    for sql in statements {
        db.execute_unprepared(sql).await?;
    }
    Ok(())
}

#[derive(DeriveMigrationName)]
pub struct OutboxTemporalClockIntegrityMigration;

#[async_trait::async_trait]
impl MigrationTrait for OutboxTemporalClockIntegrityMigration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        create_outbox_temporal_clock_integrity(manager).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        drop_outbox_temporal_clock_integrity(manager).await
    }
}

/// Durable transport intents. The event remains the owner of retention and
/// its UUID remains the remote publication identity.
pub async fn create_outbox_dispatch_attempts(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let db = manager.get_connection();
    db.execute_unprepared(
        "CREATE TABLE IF NOT EXISTS outbox_dispatch_attempts (
            id UUID NOT NULL PRIMARY KEY,
            event_id UUID NOT NULL REFERENCES sys_events(id) ON DELETE CASCADE,
            claim_token VARCHAR(128) NOT NULL,
            started_at TIMESTAMP WITH TIME ZONE NOT NULL,
            finished_at TIMESTAMP WITH TIME ZONE,
            state VARCHAR(32) NOT NULL CHECK (state IN ('open', 'confirmed', 'uncertain', 'not_started')),
            CHECK ((state = 'open') = (finished_at IS NULL)),
            CHECK (finished_at IS NULL OR finished_at >= started_at),
            UNIQUE (event_id, claim_token)
        )",
    ).await?;
    db.execute_unprepared(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_outbox_dispatch_attempts_open ON outbox_dispatch_attempts (event_id) WHERE state = 'open'",
    ).await?;
    Ok(())
}

pub async fn drop_outbox_dispatch_attempts(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    manager
        .get_connection()
        .execute_unprepared("DROP TABLE IF EXISTS outbox_dispatch_attempts")
        .await?;
    Ok(())
}

#[derive(DeriveMigrationName)]
pub struct OutboxDispatchAttemptsMigration;

#[async_trait::async_trait]
impl MigrationTrait for OutboxDispatchAttemptsMigration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        create_outbox_dispatch_attempts(manager).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        drop_outbox_dispatch_attempts(manager).await
    }
}

pub async fn create_outbox_delivery_checkpoints(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    manager
        .get_connection()
        .execute_unprepared(
            "CREATE TABLE IF NOT EXISTS outbox_delivery_checkpoints (
            event_id UUID NOT NULL PRIMARY KEY REFERENCES sys_events(id) ON DELETE CASCADE,
            route_key VARCHAR(128) NOT NULL,
            local_required BOOLEAN,
            primary_confirmed_at TIMESTAMP WITH TIME ZONE,
            CHECK (primary_confirmed_at IS NULL OR local_required IS NOT NULL)
        )",
        )
        .await?;
    Ok(())
}

pub async fn drop_outbox_delivery_checkpoints(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    manager
        .get_connection()
        .execute_unprepared("DROP TABLE IF EXISTS outbox_delivery_checkpoints")
        .await?;
    Ok(())
}

#[derive(DeriveMigrationName)]
pub struct OutboxDeliveryCheckpointsMigration;

#[async_trait::async_trait]
impl MigrationTrait for OutboxDeliveryCheckpointsMigration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        create_outbox_delivery_checkpoints(manager).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        drop_outbox_delivery_checkpoints(manager).await
    }
}

pub async fn create_outbox_consumer_positions(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    manager
        .get_connection()
        .execute_unprepared(
            "CREATE TABLE IF NOT EXISTS outbox_consumer_positions (
            cursor_key VARCHAR(128) NOT NULL,
            outbox_event_id UUID NOT NULL,
            handler_key VARCHAR(128) NOT NULL CHECK (handler_key <> cursor_key),
            route VARCHAR(128) NOT NULL,
            topic VARCHAR(128) NOT NULL,
            partition BIGINT NOT NULL CHECK (partition BETWEEN 1 AND 4294967295),
            broker_offset BIGINT NOT NULL CHECK (broker_offset >= 0),
            PRIMARY KEY (cursor_key, outbox_event_id),
            UNIQUE (cursor_key, topic, route, partition, broker_offset),
            FOREIGN KEY (outbox_event_id, handler_key)
                REFERENCES sys_event_consumer_receipts(outbox_event_id, consumer_key)
        )",
        )
        .await?;
    manager
        .get_connection()
        .execute_unprepared(
            "CREATE INDEX IF NOT EXISTS idx_outbox_consumer_positions_handler
         ON outbox_consumer_positions (outbox_event_id, handler_key)",
        )
        .await?;
    Ok(())
}

pub async fn drop_outbox_consumer_positions(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let manager = SchemaManager::new(&txn);
    let db = &txn;
    if manager.has_table("outbox_consumer_positions").await? {
        match db.get_database_backend() {
            DbBackend::Postgres => db.execute_unprepared("LOCK TABLE outbox_consumer_positions IN ACCESS EXCLUSIVE MODE NOWAIT").await?,
            DbBackend::Sqlite => db.execute_unprepared("UPDATE outbox_consumer_positions SET broker_offset = broker_offset WHERE 1 = 0").await?,
            _ => return Err(DbErr::Migration("unsupported outbox consumer position backend".into())),
        };
        if db
            .query_one_raw(Statement::from_string(
                db.get_database_backend(),
                "SELECT 1 FROM outbox_consumer_positions LIMIT 1",
            ))
            .await?
            .is_some()
        {
            return Err(DbErr::Migration(
                "unsettled Outbox consumer positions prevent rollback".into(),
            ));
        }
        db.execute_unprepared("DROP TABLE outbox_consumer_positions")
            .await?;
    }
    txn.commit().await
}

#[derive(DeriveMigrationName)]
pub struct OutboxConsumerPositionsMigration;

#[async_trait::async_trait]
impl MigrationTrait for OutboxConsumerPositionsMigration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        create_outbox_consumer_positions(manager).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        drop_outbox_consumer_positions(manager).await
    }
}

pub async fn create_outbox_iggy_cutovers(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    manager.get_connection().execute_unprepared(
        "CREATE TABLE IF NOT EXISTS outbox_iggy_cutovers (
            target_route VARCHAR(128) PRIMARY KEY NOT NULL CHECK (length(target_route) BETWEEN 1 AND 128),
            source_route VARCHAR(128) NOT NULL CHECK (length(source_route) BETWEEN 1 AND 128 AND source_route <> target_route),
            group_name VARCHAR(128) NOT NULL CHECK (length(group_name) BETWEEN 1 AND 128),
            boundaries JSONB NOT NULL,
            initialized BOOLEAN NOT NULL DEFAULT FALSE
        )",
    ).await?;
    Ok(())
}

pub async fn drop_outbox_iggy_cutovers(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    if SchemaManager::new(&txn)
        .has_table("outbox_iggy_cutovers")
        .await?
    {
        let backend = txn.get_database_backend();
        match backend {
            DbBackend::Postgres => {
                txn.execute_unprepared(
                    "LOCK TABLE outbox_iggy_cutovers IN ACCESS EXCLUSIVE MODE NOWAIT",
                )
                .await?
            }
            DbBackend::Sqlite => {
                txn.execute_unprepared(
                    "UPDATE outbox_iggy_cutovers SET initialized = initialized WHERE 1 = 0",
                )
                .await?
            }
            _ => {
                return Err(DbErr::Migration(
                    "unsupported outbox cutover backend".into(),
                ));
            }
        };
        if txn
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT 1 FROM outbox_iggy_cutovers LIMIT 1",
            ))
            .await?
            .is_some()
        {
            return Err(DbErr::Migration(
                "durable Iggy cutover evidence prevents schema rollback".into(),
            ));
        }
        txn.execute_unprepared("DROP TABLE outbox_iggy_cutovers")
            .await?;
    }
    txn.commit().await
}

#[derive(DeriveMigrationName)]
pub struct OutboxIggyCutoversMigration;

#[async_trait::async_trait]
impl MigrationTrait for OutboxIggyCutoversMigration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        create_outbox_iggy_cutovers(manager).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        drop_outbox_iggy_cutovers(manager).await
    }
}

async fn add_consumer_route_column(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    if !manager
        .has_column("sys_event_consumers", "route_key")
        .await?
    {
        let route_check = match manager.get_database_backend() {
            DbBackend::Postgres => {
                "octet_length(route_key) BETWEEN 1 AND 128 AND trim(route_key) = route_key"
            }
            DbBackend::Sqlite => {
                "typeof(route_key) = 'text' AND instr(route_key, char(0)) = 0 AND \
                 length(CAST(route_key AS BLOB)) BETWEEN 1 AND 128 AND trim(route_key) = route_key"
            }
            _ => {
                return Err(DbErr::Migration(
                    "unsupported outbox consumer route backend".into(),
                ));
            }
        };
        manager
            .get_connection()
            .execute_unprepared(&format!(
                "ALTER TABLE sys_event_consumers ADD COLUMN route_key VARCHAR(128) \
             CHECK (route_key IS NULL OR ({route_check}))"
            ))
            .await?;
    }
    Ok(())
}

pub async fn create_outbox_consumer_routes(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    set_outbox_consumer_routes(manager, true).await
}

pub async fn drop_outbox_consumer_routes(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    set_outbox_consumer_routes(manager, false).await
}

async fn set_outbox_consumer_routes(
    manager: &SchemaManager<'_>,
    install: bool,
) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let manager = SchemaManager::new(&txn);
    let backend = txn.get_database_backend();
    match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared(
                "LOCK TABLE sys_event_consumers, sys_events, sys_event_consumer_receipts IN ACCESS EXCLUSIVE MODE NOWAIT",
            ).await?;
            txn.execute_unprepared(
                "LOCK TABLE outbox_delivery_checkpoints IN ACCESS SHARE MODE NOWAIT",
            )
            .await?;
        }
        DbBackend::Sqlite => {
            txn.execute_unprepared(
                "UPDATE sys_event_consumers SET consumer_key = consumer_key WHERE 1 = 0",
            )
            .await?;
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox consumer route backend".into(),
            ));
        }
    }
    if install {
        add_consumer_route_column(&manager).await?;
    } else if manager
        .has_column("sys_event_consumers", "route_key")
        .await?
    {
        if txn
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT 1 FROM sys_event_consumers WHERE route_key IS NOT NULL LIMIT 1",
            ))
            .await?
            .is_some()
        {
            return Err(DbErr::Migration(
                "route-scoped Outbox consumers must be retired before schema rollback".into(),
            ));
        }
        drop_outbox_ack_time_integrity(&manager).await?;
        drop_outbox_consumer_receipt_integrity(&manager).await?;
        drop_outbox_event_envelope_integrity(&manager).await?;
        txn.execute_unprepared("ALTER TABLE sys_event_consumers DROP COLUMN route_key")
            .await?;
    }
    create_outbox_event_envelope_integrity(&manager).await?;
    create_outbox_consumer_receipt_integrity(&manager).await?;
    create_outbox_ack_time_integrity(&manager).await?;
    create_outbox_trigger_schema_fence(&manager).await?;
    txn.commit().await
}

#[derive(DeriveMigrationName)]
pub struct OutboxConsumerRoutesMigration;

#[async_trait::async_trait]
impl MigrationTrait for OutboxConsumerRoutesMigration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        create_outbox_consumer_routes(manager).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        drop_outbox_consumer_routes(manager).await
    }
}

// These installers also serve historical migrations which precede route scopes.
fn render_consumer_route_guards(sql: &str, scoped: bool) -> String {
    use crate::consumers::subscription_route_predicate;

    let checkpoints = "outbox_delivery_checkpoints";
    let schema_checkpoints = "%1$I.outbox_delivery_checkpoints";
    let mut sql = sql.to_owned();
    for (marker, route, event, table) in [
        ("EVENT", "c.route_key", "OLD.id", checkpoints),
        ("RETIRE", "OLD.route_key", "e.id", checkpoints),
        ("RECEIPT", "c.route_key", "NEW.outbox_event_id", checkpoints),
        ("ACK_EVENT", "c.route_key", "$1", schema_checkpoints),
        ("ACK_RETIRE", "$4", "e.id", schema_checkpoints),
    ] {
        let predicate = if scoped {
            format!("AND {}", subscription_route_predicate(route, event, table))
        } else {
            String::new()
        };
        sql = sql.replace(&format!("/* ROUTE_{marker} */"), &predicate);
    }
    sql.replace("/* ACK_ROUTE_ARG */", if scoped { ", OLD.route_key" } else { "" })
        .replace("/* LOCK_ROUTE_FOR_RETIRE */", if scoped {
            "LOCK TABLE outbox_delivery_checkpoints IN ACCESS SHARE MODE NOWAIT;"
        } else { "" })
        .replace("/* LOCK_ROUTE_FOR_RECEIPT */", if scoped {
            "LOCK TABLE outbox_delivery_checkpoints IN ACCESS SHARE MODE NOWAIT;"
        } else { "" })
        .replace("/* LOCK_ACK_ROUTE */", if scoped {
            "EXECUTE format('LOCK TABLE %I.outbox_delivery_checkpoints IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA);"
        } else { "" })
}

const POSTGRES_DELIVERY_HISTORY_GUARDS: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_dispatch_attempt() RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'TRUNCATE' THEN
        RAISE EXCEPTION 'outbox attempt history cannot be truncated' USING ERRCODE = '23514';
    ELSIF TG_OP = 'DELETE' THEN
        IF OLD.state = 'open' OR EXISTS (SELECT 1 FROM sys_events WHERE id = OLD.event_id) THEN
            RAISE EXCEPTION 'outbox attempt history follows terminal event retention' USING ERRCODE = '23514';
        END IF;
        RETURN OLD;
    ELSIF TG_OP = 'INSERT' THEN
        IF NEW.state <> 'open' OR NEW.finished_at IS NOT NULL OR length(trim(NEW.claim_token)) = 0 THEN
            RAISE EXCEPTION 'outbox attempt must start open' USING ERRCODE = '23514';
        END IF;
        -- Canonical writers already own this row. Direct child writers must
        -- never wait for the parent while holding a child/unique-index lock.
        PERFORM 1 FROM sys_events WHERE id = NEW.event_id AND status = 'pending'
            AND claimed_by = NEW.claim_token AND claimed_at IS NOT NULL
            AND claimed_at <= NEW.started_at FOR UPDATE NOWAIT;
        IF NOT FOUND OR NOT EXISTS (SELECT 1 FROM outbox_delivery_checkpoints WHERE event_id = NEW.event_id) THEN
            RAISE EXCEPTION 'outbox attempt requires its current claim and route' USING ERRCODE = '23514';
        END IF;
        RETURN NEW;
    END IF;
    IF ROW(NEW.id, NEW.event_id, NEW.claim_token, NEW.started_at)
       IS DISTINCT FROM ROW(OLD.id, OLD.event_id, OLD.claim_token, OLD.started_at)
       OR OLD.state <> 'open' OR NEW.state NOT IN ('confirmed', 'uncertain', 'not_started')
       OR NEW.finished_at IS NULL OR NEW.finished_at < OLD.started_at THEN
        RAISE EXCEPTION 'outbox attempt identity and closed outcome are immutable' USING ERRCODE = '23514';
    END IF;
    PERFORM 1 FROM sys_events WHERE id = OLD.event_id AND claimed_by IS NULL AND claimed_at IS NULL
        AND ((NEW.state = 'confirmed' AND status = 'dispatched')
          OR (NEW.state = 'uncertain' AND status IN ('pending', 'failed'))
          OR (NEW.state = 'not_started' AND status = 'pending')) FOR UPDATE NOWAIT;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'outbox attempt outcome requires matching event transition' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $$;

CREATE OR REPLACE FUNCTION outbox_guard_delivery_checkpoint() RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'TRUNCATE' THEN
        RAISE EXCEPTION 'outbox checkpoint history cannot be truncated' USING ERRCODE = '23514';
    ELSIF TG_OP = 'DELETE' THEN
        IF EXISTS (SELECT 1 FROM sys_events WHERE id = OLD.event_id) THEN
            RAISE EXCEPTION 'outbox checkpoint follows event retention' USING ERRCODE = '23514';
        END IF;
        RETURN OLD;
    ELSIF TG_OP = 'INSERT' THEN
        IF NEW.local_required IS NOT NULL OR NEW.primary_confirmed_at IS NOT NULL
           OR length(NEW.route_key) NOT BETWEEN 1 AND 128 OR trim(NEW.route_key) <> NEW.route_key THEN
            RAISE EXCEPTION 'outbox route must start unconfirmed' USING ERRCODE = '23514';
        END IF;
        PERFORM 1 FROM sys_events WHERE id = NEW.event_id AND status = 'pending'
            AND claimed_by IS NOT NULL AND claimed_at IS NOT NULL FOR UPDATE NOWAIT;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'outbox route requires a pending claim' USING ERRCODE = '23514';
        END IF;
        RETURN NEW;
    END IF;
    IF NEW.event_id IS DISTINCT FROM OLD.event_id OR NEW.route_key IS DISTINCT FROM OLD.route_key
       OR NOT ((OLD.local_required IS NULL AND NEW.local_required IS NOT NULL AND NEW.primary_confirmed_at IS NULL)
            OR (OLD.local_required IS NOT NULL AND NEW.local_required IS NOT DISTINCT FROM OLD.local_required
                AND OLD.primary_confirmed_at IS NULL AND NEW.primary_confirmed_at IS NOT NULL)) THEN
        RAISE EXCEPTION 'outbox route, topology and confirmed checkpoint are immutable' USING ERRCODE = '23514';
    END IF;
    PERFORM 1 FROM sys_events e WHERE e.id = OLD.event_id AND e.status = 'pending'
        AND e.claimed_at IS NOT NULL AND EXISTS (
            SELECT 1 FROM outbox_dispatch_attempts a WHERE a.event_id = e.id AND a.state = 'open'
                AND a.claim_token = e.claimed_by
                AND (NEW.primary_confirmed_at IS NULL OR NEW.primary_confirmed_at >= a.started_at)
        ) FOR UPDATE NOWAIT;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'outbox checkpoint requires an open current attempt' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $$;

CREATE OR REPLACE FUNCTION outbox_guard_history_parent() RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'TRUNCATE' THEN
        RAISE EXCEPTION 'outbox history cannot be truncated with its parent' USING ERRCODE = '23514';
    END IF;
    IF EXISTS (SELECT 1 FROM outbox_dispatch_attempts WHERE event_id = OLD.id AND state = 'open') THEN
        RAISE EXCEPTION 'outbox event has unresolved dispatch evidence' USING ERRCODE = '23514';
    END IF;
    RETURN OLD;
END $$;
"#;

const SQLITE_DELIVERY_HISTORY_GUARDS: &str = r#"
CREATE TRIGGER outbox_attempt_insert_guard BEFORE INSERT ON outbox_dispatch_attempts
WHEN NEW.state <> 'open' OR NEW.finished_at IS NOT NULL OR length(trim(NEW.claim_token)) = 0
 OR EXISTS (SELECT 1 FROM outbox_dispatch_attempts a WHERE a.id = NEW.id OR a.rowid = NEW.rowid
      OR (a.event_id = NEW.event_id AND (a.claim_token = NEW.claim_token OR a.state = 'open')))
 OR NOT EXISTS (SELECT 1 FROM sys_events e WHERE e.id = NEW.event_id AND e.status = 'pending'
      AND e.claimed_by = NEW.claim_token AND e.claimed_at IS NOT NULL AND e.claimed_at <= NEW.started_at)
 OR NOT EXISTS (SELECT 1 FROM outbox_delivery_checkpoints WHERE event_id = NEW.event_id)
BEGIN SELECT RAISE(ABORT, 'invalid or replacement outbox attempt admission'); END;

CREATE TRIGGER outbox_attempt_update_guard BEFORE UPDATE ON outbox_dispatch_attempts
WHEN NEW.id IS NOT OLD.id OR NEW.rowid IS NOT OLD.rowid OR NEW.event_id IS NOT OLD.event_id
 OR NEW.claim_token IS NOT OLD.claim_token OR NEW.started_at IS NOT OLD.started_at
 OR OLD.state <> 'open' OR NEW.state NOT IN ('confirmed', 'uncertain', 'not_started')
 OR NEW.finished_at IS NULL OR NEW.finished_at < OLD.started_at
 OR NOT EXISTS (SELECT 1 FROM sys_events e WHERE e.id = OLD.event_id
      AND e.claimed_by IS NULL AND e.claimed_at IS NULL
      AND ((NEW.state = 'confirmed' AND e.status = 'dispatched')
        OR (NEW.state = 'uncertain' AND e.status IN ('pending', 'failed'))
        OR (NEW.state = 'not_started' AND e.status = 'pending')))
BEGIN SELECT RAISE(ABORT, 'invalid outbox attempt transition'); END;

CREATE TRIGGER outbox_attempt_delete_guard BEFORE DELETE ON outbox_dispatch_attempts
WHEN OLD.state = 'open' OR EXISTS (SELECT 1 FROM sys_events WHERE id = OLD.event_id)
BEGIN SELECT RAISE(ABORT, 'outbox attempt history follows terminal event retention'); END;

CREATE TRIGGER outbox_checkpoint_insert_guard BEFORE INSERT ON outbox_delivery_checkpoints
WHEN NEW.local_required IS NOT NULL OR NEW.primary_confirmed_at IS NOT NULL
 OR typeof(NEW.route_key) <> 'text' OR length(NEW.route_key) NOT BETWEEN 1 AND 128
 OR trim(NEW.route_key) <> NEW.route_key
 OR EXISTS (SELECT 1 FROM outbox_delivery_checkpoints c WHERE c.event_id = NEW.event_id OR c.rowid = NEW.rowid)
 OR NOT EXISTS (SELECT 1 FROM sys_events e WHERE e.id = NEW.event_id AND e.status = 'pending'
      AND e.claimed_by IS NOT NULL AND e.claimed_at IS NOT NULL)
BEGIN SELECT RAISE(ABORT, 'invalid or replacement outbox route admission'); END;

CREATE TRIGGER outbox_checkpoint_update_guard BEFORE UPDATE ON outbox_delivery_checkpoints
WHEN NEW.event_id IS NOT OLD.event_id OR NEW.rowid IS NOT OLD.rowid OR NEW.route_key IS NOT OLD.route_key
 OR NOT ((OLD.local_required IS NULL AND typeof(NEW.local_required) = 'integer'
          AND NEW.local_required IN (0, 1) AND NEW.primary_confirmed_at IS NULL)
      OR (OLD.local_required IS NOT NULL AND NEW.local_required IS OLD.local_required
          AND OLD.primary_confirmed_at IS NULL AND NEW.primary_confirmed_at IS NOT NULL))
 OR NOT EXISTS (SELECT 1 FROM sys_events e JOIN outbox_dispatch_attempts a ON a.event_id = e.id
      WHERE e.id = OLD.event_id AND e.status = 'pending' AND e.claimed_at IS NOT NULL
        AND a.state = 'open' AND a.claim_token = e.claimed_by
        AND (NEW.primary_confirmed_at IS NULL OR NEW.primary_confirmed_at >= a.started_at))
BEGIN SELECT RAISE(ABORT, 'invalid outbox checkpoint transition'); END;

CREATE TRIGGER outbox_checkpoint_delete_guard BEFORE DELETE ON outbox_delivery_checkpoints
WHEN EXISTS (SELECT 1 FROM sys_events WHERE id = OLD.event_id)
BEGIN SELECT RAISE(ABORT, 'outbox checkpoint follows event retention'); END;

CREATE TRIGGER outbox_history_parent_delete_guard BEFORE DELETE ON sys_events
WHEN EXISTS (SELECT 1 FROM outbox_dispatch_attempts WHERE event_id = OLD.id AND state = 'open')
BEGIN SELECT RAISE(ABORT, 'outbox event has unresolved dispatch evidence'); END;
"#;

/// One installer for the standalone and platform migration paths. Existing
/// history is preserved; old attempts predating checkpoints are not fabricated.
pub async fn create_outbox_delivery_history_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let nested = SchemaManager::new(&txn);
    let manager = &nested;
    let db = manager.get_connection();
    let backend = manager.get_database_backend();
    match backend {
        DbBackend::Postgres => {
            db.execute_unprepared("LOCK TABLE sys_events, outbox_delivery_checkpoints, outbox_dispatch_attempts IN SHARE ROW EXCLUSIVE MODE NOWAIT").await?;
        }
        DbBackend::Sqlite => {
            db.execute_unprepared("UPDATE sys_events SET retry_count = retry_count WHERE 1 = 0")
                .await?;
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox delivery history backend".into(),
            ));
        }
    }
    drop_outbox_delivery_history_integrity(manager).await?;
    match backend {
        DbBackend::Postgres => {
            db.execute_unprepared(POSTGRES_DELIVERY_HISTORY_GUARDS)
                .await?;
            for sql in [
                "CREATE TRIGGER outbox_attempt_guard BEFORE INSERT OR UPDATE OR DELETE ON outbox_dispatch_attempts FOR EACH ROW EXECUTE FUNCTION outbox_guard_dispatch_attempt()",
                "CREATE TRIGGER outbox_attempt_no_truncate BEFORE TRUNCATE ON outbox_dispatch_attempts FOR EACH STATEMENT EXECUTE FUNCTION outbox_guard_dispatch_attempt()",
                "CREATE TRIGGER outbox_checkpoint_guard BEFORE INSERT OR UPDATE OR DELETE ON outbox_delivery_checkpoints FOR EACH ROW EXECUTE FUNCTION outbox_guard_delivery_checkpoint()",
                "CREATE TRIGGER outbox_checkpoint_no_truncate BEFORE TRUNCATE ON outbox_delivery_checkpoints FOR EACH STATEMENT EXECUTE FUNCTION outbox_guard_delivery_checkpoint()",
                "CREATE TRIGGER outbox_history_parent_delete_guard BEFORE DELETE ON sys_events FOR EACH ROW EXECUTE FUNCTION outbox_guard_history_parent()",
                "CREATE TRIGGER outbox_history_parent_no_truncate BEFORE TRUNCATE ON sys_events FOR EACH STATEMENT EXECUTE FUNCTION outbox_guard_history_parent()",
            ] {
                db.execute_unprepared(sql).await?;
            }
        }
        DbBackend::Sqlite => {
            db.execute_unprepared(SQLITE_DELIVERY_HISTORY_GUARDS)
                .await?;
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox delivery history backend".into(),
            ));
        }
    }
    txn.commit().await
}

/// Used only by explicit schema teardown, not a production downgrade.
async fn drop_outbox_delivery_history_integrity(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let db = manager.get_connection();
    let statements: &[&str] = match manager.get_database_backend() {
        DbBackend::Postgres => &[
            "DROP TRIGGER IF EXISTS outbox_attempt_guard ON outbox_dispatch_attempts",
            "DROP TRIGGER IF EXISTS outbox_attempt_no_truncate ON outbox_dispatch_attempts",
            "DROP TRIGGER IF EXISTS outbox_checkpoint_guard ON outbox_delivery_checkpoints",
            "DROP TRIGGER IF EXISTS outbox_checkpoint_no_truncate ON outbox_delivery_checkpoints",
            "DROP TRIGGER IF EXISTS outbox_history_parent_delete_guard ON sys_events",
            "DROP TRIGGER IF EXISTS outbox_history_parent_no_truncate ON sys_events",
            "DROP FUNCTION IF EXISTS outbox_guard_dispatch_attempt()",
            "DROP FUNCTION IF EXISTS outbox_guard_delivery_checkpoint()",
            "DROP FUNCTION IF EXISTS outbox_guard_history_parent()",
        ],
        DbBackend::Sqlite => &[
            "DROP TRIGGER IF EXISTS outbox_attempt_insert_guard",
            "DROP TRIGGER IF EXISTS outbox_attempt_update_guard",
            "DROP TRIGGER IF EXISTS outbox_attempt_delete_guard",
            "DROP TRIGGER IF EXISTS outbox_checkpoint_insert_guard",
            "DROP TRIGGER IF EXISTS outbox_checkpoint_update_guard",
            "DROP TRIGGER IF EXISTS outbox_checkpoint_delete_guard",
            "DROP TRIGGER IF EXISTS outbox_history_parent_delete_guard",
        ],
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox delivery history backend".into(),
            ));
        }
    };
    for sql in statements {
        db.execute_unprepared(sql).await?;
    }
    Ok(())
}

const POSTGRES_EVENT_ENVELOPE_GUARD: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_event_envelope() RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'UPDATE' THEN
        IF ROW(NEW.id, NEW.tenant_id, NEW.event_type, NEW.schema_version, NEW.payload, NEW.created_at)
           IS DISTINCT FROM ROW(OLD.id, OLD.tenant_id, OLD.event_type, OLD.schema_version, OLD.payload, OLD.created_at) THEN
            RAISE EXCEPTION 'outbox event envelope is immutable' USING ERRCODE = '23514';
        END IF;
        RETURN NEW;
    END IF;
    IF OLD.status NOT IN ('dispatched', 'failed') OR OLD.claimed_by IS NOT NULL
        OR OLD.claimed_at IS NOT NULL OR (OLD.status = 'dispatched' AND OLD.dispatched_at IS NULL) THEN
        RAISE EXCEPTION 'outbox event is not terminal and unclaimed' USING ERRCODE = '23514';
    END IF;
    -- Retention takes this lock before event rows. A direct DELETE must
    -- fail rather than wait for the registry in reverse lock order.
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'outbox event deletion requires READ COMMITTED' USING ERRCODE = '23514';
    END IF;
    LOCK TABLE sys_event_consumers IN SHARE MODE NOWAIT;
    IF EXISTS (SELECT 1 FROM sys_event_consumers c WHERE c.event_type = OLD.event_type
    /* ROUTE_EVENT */
    AND NOT EXISTS (SELECT 1 FROM sys_event_consumer_receipts a
        WHERE a.outbox_event_id = OLD.id AND a.consumer_key = c.consumer_key AND a.event_type = c.event_type)) THEN
        RAISE EXCEPTION 'outbox event still has required consumer acknowledgements' USING ERRCODE = '23514';
    END IF;
    RETURN OLD;
END $$;
"#;

const POSTGRES_EVENT_STATE_GUARD: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_event_state() RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE
    open_attempt_count BIGINT;
    open_attempt_token TEXT;
    open_attempt_started_at TIMESTAMPTZ;
    now_at TIMESTAMPTZ;
    broker_only_confirmed boolean := false;
BEGIN
    IF TG_OP = 'INSERT' THEN
        IF NEW.status <> 'pending' OR NEW.retry_count <> 0
           OR NEW.next_attempt_at IS NOT NULL OR NEW.last_error IS NOT NULL
           OR NEW.claimed_by IS NOT NULL OR NEW.claimed_at IS NOT NULL
           OR NEW.dispatched_at IS NOT NULL THEN
            RAISE EXCEPTION 'outbox event must be inserted in the pristine pending state' USING ERRCODE = '23514';
        END IF;
        RETURN NEW;
    END IF;
    IF NEW.status NOT IN ('pending', 'dispatched', 'failed') OR NEW.retry_count < 0
       OR ((NEW.claimed_by IS NULL) <> (NEW.claimed_at IS NULL))
       OR (NEW.claimed_by IS NOT NULL AND (btrim(NEW.claimed_by) = '' OR length(NEW.claimed_by) > 128))
       OR (NEW.last_error IS NOT NULL AND length(NEW.last_error) > 2048) THEN
        RAISE EXCEPTION 'invalid outbox event state fields' USING ERRCODE = '23514';
    END IF;
    IF ROW(NEW.status, NEW.retry_count, NEW.next_attempt_at, NEW.last_error,
           NEW.claimed_by, NEW.claimed_at, NEW.dispatched_at)
       IS NOT DISTINCT FROM
       ROW(OLD.status, OLD.retry_count, OLD.next_attempt_at, OLD.last_error,
           OLD.claimed_by, OLD.claimed_at, OLD.dispatched_at) THEN
        RETURN NEW;
    END IF;
    SELECT COUNT(*), MIN(claim_token), MIN(started_at)
      INTO open_attempt_count, open_attempt_token, open_attempt_started_at
      FROM outbox_dispatch_attempts
     WHERE event_id = OLD.id AND state = 'open';
    now_at := clock_timestamp();
    /* BROKER_RECOVERY_PREFLIGHT */
    IF OLD.status = 'pending' AND NEW.status = 'pending' THEN
        -- Claim acquisition, renewal/reclaim, and pre-publication release.
        IF NEW.retry_count = OLD.retry_count
           AND NEW.next_attempt_at IS NOT DISTINCT FROM OLD.next_attempt_at
           AND NEW.last_error IS NOT DISTINCT FROM OLD.last_error
           AND OLD.dispatched_at IS NULL AND NEW.dispatched_at IS NULL THEN
            IF OLD.claimed_by IS NULL AND OLD.claimed_at IS NULL
               AND NEW.claimed_by IS NOT NULL AND NEW.claimed_at IS NOT NULL THEN
                IF NEW.claimed_at < OLD.created_at OR NEW.claimed_at > now_at THEN
                    RAISE EXCEPTION 'outbox claim timestamp is outside the event lifetime' USING ERRCODE = '23514';
                END IF;
                RETURN NEW;
            ELSIF OLD.claimed_by IS NOT NULL AND OLD.claimed_at IS NOT NULL
               AND NEW.claimed_by IS NOT NULL AND NEW.claimed_at IS NOT NULL THEN
                IF NEW.claimed_by = OLD.claimed_by
                   OR NEW.claimed_at < OLD.claimed_at OR NEW.claimed_at > now_at THEN
                    RAISE EXCEPTION 'outbox claim renewal must rotate its token monotonically' USING ERRCODE = '23514';
                END IF;
                RETURN NEW;
            ELSIF OLD.claimed_by IS NOT NULL AND OLD.claimed_at IS NOT NULL
               AND NEW.claimed_by IS NULL AND NEW.claimed_at IS NULL THEN
                IF open_attempt_count > 1
                   OR (open_attempt_count = 1 AND open_attempt_token IS DISTINCT FROM OLD.claimed_by) THEN
                    RAISE EXCEPTION 'outbox claim release does not own the open attempt' USING ERRCODE = '23514';
                END IF;
                RETURN NEW;
            END IF;
        END IF;
        -- A retry is a claimed, charged outcome with one unresolved intent.
        IF NEW.retry_count::BIGINT = OLD.retry_count::BIGINT + 1
           AND OLD.claimed_by IS NOT NULL AND OLD.claimed_at IS NOT NULL
           AND NEW.claimed_by IS NULL AND NEW.claimed_at IS NULL
           AND OLD.dispatched_at IS NULL AND NEW.dispatched_at IS NULL
           AND NEW.last_error IS NOT NULL AND btrim(NEW.last_error) <> ''
           AND NEW.next_attempt_at IS NOT NULL
           AND NEW.next_attempt_at >= OLD.claimed_at + interval '1 millisecond'
           AND NEW.next_attempt_at <= OLD.claimed_at + interval '7300 days'
           AND open_attempt_count = 1 AND open_attempt_started_at <= now_at THEN
            RETURN NEW;
        END IF;
    END IF;
    -- Terminal failure is either an unpublishable envelope (no intent) or
    -- the close of the one current/previously interrupted open intent.
    IF OLD.status = 'pending' AND NEW.status = 'failed'
       AND OLD.claimed_by IS NOT NULL AND OLD.claimed_at IS NOT NULL
       AND NEW.claimed_by IS NULL AND NEW.claimed_at IS NULL
       AND OLD.dispatched_at IS NULL AND NEW.dispatched_at IS NULL
       AND NEW.next_attempt_at IS NULL
       AND NEW.last_error IS NOT NULL AND btrim(NEW.last_error) <> ''
       AND (NEW.retry_count::BIGINT = OLD.retry_count::BIGINT + 1
            OR (OLD.retry_count = 2147483647 AND NEW.retry_count = OLD.retry_count))
       AND open_attempt_count <= 1
       AND (open_attempt_count = 0 OR open_attempt_started_at <= now_at) THEN
        RETURN NEW;
    END IF;
    -- Successful delivery must be backed by the exact current open attempt.
    -- The legacy unfenced ACK path is admitted only for an unclaimed row with
    -- no unresolved intent.
    IF OLD.status = 'pending' AND NEW.status = 'dispatched'
       AND NEW.retry_count = OLD.retry_count
       AND OLD.dispatched_at IS NULL AND NEW.dispatched_at IS NOT NULL
       AND NEW.dispatched_at >= OLD.created_at AND NEW.dispatched_at <= now_at
       AND NEW.claimed_by IS NULL AND NEW.claimed_at IS NULL
       AND NEW.last_error IS NULL AND NEW.next_attempt_at IS NULL
       AND (
            (OLD.claimed_by IS NOT NULL AND OLD.claimed_at IS NOT NULL
             AND open_attempt_count = 1
             AND (open_attempt_token = OLD.claimed_by OR broker_only_confirmed)
             AND open_attempt_started_at <= NEW.dispatched_at)
            OR
            (OLD.claimed_by IS NULL AND OLD.claimed_at IS NULL
             AND open_attempt_count = 0)
       ) THEN
        RETURN NEW;
    END IF;
    -- DLQ replay is the only terminal-to-pending transition. It preserves the
    -- immutable envelope and requires all prior delivery intents to be closed.
    IF OLD.status = 'failed' AND NEW.status = 'pending'
       AND OLD.retry_count > 0 AND NEW.retry_count = 0
       AND OLD.claimed_by IS NULL AND OLD.claimed_at IS NULL
       AND NEW.claimed_by IS NULL AND NEW.claimed_at IS NULL
       AND OLD.dispatched_at IS NULL AND NEW.dispatched_at IS NULL
       AND OLD.next_attempt_at IS NULL AND NEW.next_attempt_at IS NULL
       AND NEW.last_error IS NULL
       AND open_attempt_count = 0 THEN
        RETURN NEW;
    END IF;
    RAISE EXCEPTION 'invalid outbox event state transition' USING ERRCODE = '23514';
END $$;
"#;

const SQLITE_EVENT_ENVELOPE_GUARDS: &str = r#"
-- REPLACE may otherwise implicitly delete the old row and its children even
-- with recursive_triggers OFF. Preserve the exact-key DO NOTHING contract
-- used by write-once publishers; a different physical alias is not replay.
CREATE UNIQUE INDEX IF NOT EXISTS uq_sys_events_uuid_identity ON sys_events (replace(replace(replace(replace(lower(CASE WHEN typeof(id) = 'blob' THEN hex(id) ELSE CAST(id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', ''));
CREATE TRIGGER outbox_event_insert_identity_guard BEFORE INSERT ON sys_events
BEGIN
    SELECT CASE
        WHEN EXISTS (SELECT 1 FROM sys_events e WHERE e.rowid = NEW.rowid AND e.id IS NOT NEW.id)
        THEN RAISE(ABORT, 'outbox event rowid replacement is forbidden')
        WHEN EXISTS (SELECT 1 FROM sys_events e WHERE replace(replace(replace(replace(lower(CASE WHEN typeof(e.id) = 'blob' THEN hex(e.id) ELSE CAST(e.id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') = replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.id) = 'blob' THEN hex(NEW.id) ELSE CAST(NEW.id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') AND e.id IS NOT NEW.id)
        THEN RAISE(ABORT, 'outbox event UUID representation conflicts')
        WHEN EXISTS (SELECT 1 FROM sys_events e WHERE e.id = NEW.id)
        THEN RAISE(IGNORE)
    END;
END;

CREATE TRIGGER outbox_event_envelope_guard BEFORE UPDATE ON sys_events
WHEN NEW.id IS NOT OLD.id OR NEW.rowid IS NOT OLD.rowid OR NEW.tenant_id IS NOT OLD.tenant_id
    OR NEW.event_type IS NOT OLD.event_type OR NEW.schema_version IS NOT OLD.schema_version
    OR NEW.payload IS NOT OLD.payload OR NEW.created_at IS NOT OLD.created_at
BEGIN SELECT RAISE(ABORT, 'outbox event envelope is immutable'); END;

CREATE TRIGGER outbox_event_retention_guard BEFORE DELETE ON sys_events
WHEN OLD.status NOT IN ('dispatched', 'failed') OR OLD.claimed_by IS NOT NULL
    OR OLD.claimed_at IS NOT NULL OR (OLD.status = 'dispatched' AND OLD.dispatched_at IS NULL)
    OR EXISTS (SELECT 1 FROM sys_event_consumers c WHERE c.event_type = OLD.event_type
    /* ROUTE_EVENT */
    AND NOT EXISTS (SELECT 1 FROM sys_event_consumer_receipts a
        WHERE a.outbox_event_id = OLD.id AND a.consumer_key = c.consumer_key AND a.event_type = c.event_type))
BEGIN SELECT RAISE(ABORT, 'outbox event is not terminal, unclaimed and acknowledged'); END;
"#;

const SQLITE_EVENT_STATE_GUARDS: &str = r#"
CREATE TRIGGER outbox_event_state_insert_guard BEFORE INSERT ON sys_events
WHEN NEW.status IS NOT 'pending' OR typeof(NEW.retry_count) <> 'integer' OR NEW.retry_count IS NOT 0
 OR NEW.next_attempt_at IS NOT NULL OR NEW.last_error IS NOT NULL
 OR NEW.claimed_by IS NOT NULL OR NEW.claimed_at IS NOT NULL OR NEW.dispatched_at IS NOT NULL
 OR julianday(NEW.created_at) IS NULL
BEGIN SELECT RAISE(ABORT, 'outbox event must be inserted in the pristine pending state'); END;

CREATE TRIGGER outbox_event_state_update_guard BEFORE UPDATE ON sys_events
WHEN NOT (
    (NEW.status IS OLD.status AND NEW.retry_count IS OLD.retry_count
     AND NEW.next_attempt_at IS OLD.next_attempt_at AND NEW.last_error IS OLD.last_error
     AND NEW.claimed_by IS OLD.claimed_by AND NEW.claimed_at IS OLD.claimed_at
     AND NEW.dispatched_at IS OLD.dispatched_at)
 OR (
    OLD.status IS 'pending' AND NEW.status IS 'pending'
    AND NEW.retry_count IS OLD.retry_count
    AND NEW.next_attempt_at IS OLD.next_attempt_at AND NEW.last_error IS OLD.last_error
    AND OLD.dispatched_at IS NULL AND NEW.dispatched_at IS NULL
    AND (
        (OLD.claimed_by IS NULL AND OLD.claimed_at IS NULL
         AND NEW.claimed_by IS NOT NULL AND typeof(NEW.claimed_by) = 'text'
         AND length(trim(NEW.claimed_by)) BETWEEN 1 AND 128
         AND NEW.claimed_at IS NOT NULL AND julianday(NEW.claimed_at) IS NOT NULL
         AND julianday(OLD.created_at) IS NOT NULL
         AND julianday(NEW.claimed_at) >= julianday(OLD.created_at)
         AND julianday(NEW.claimed_at) <= julianday('now'))
      OR
        (OLD.claimed_by IS NOT NULL AND OLD.claimed_at IS NOT NULL
         AND NEW.claimed_by IS NOT NULL AND typeof(NEW.claimed_by) = 'text'
         AND length(trim(NEW.claimed_by)) BETWEEN 1 AND 128
         AND NEW.claimed_by IS NOT OLD.claimed_by
         AND NEW.claimed_at IS NOT NULL AND julianday(NEW.claimed_at) IS NOT NULL
         AND julianday(OLD.claimed_at) IS NOT NULL
         AND julianday(NEW.claimed_at) >= julianday(OLD.claimed_at)
         AND julianday(NEW.claimed_at) <= julianday('now'))
      OR
        (OLD.claimed_by IS NOT NULL AND OLD.claimed_at IS NOT NULL
         AND julianday(OLD.claimed_at) IS NOT NULL
         AND NEW.claimed_by IS NULL AND NEW.claimed_at IS NULL
         AND (
             NOT EXISTS (SELECT 1 FROM outbox_dispatch_attempts a
                         WHERE a.event_id = OLD.id AND a.state = 'open')
             OR
             ((SELECT COUNT(*) FROM outbox_dispatch_attempts a
               WHERE a.event_id = OLD.id AND a.state = 'open') = 1
              AND EXISTS (SELECT 1 FROM outbox_dispatch_attempts a
                          WHERE a.event_id = OLD.id AND a.state = 'open'
                            AND a.claim_token = OLD.claimed_by))
         ))
    )
 )
 OR (
    OLD.status IS 'pending' AND NEW.status IS 'pending'
    AND typeof(NEW.retry_count) = 'integer' AND typeof(OLD.retry_count) = 'integer'
    AND NEW.retry_count = OLD.retry_count + 1
    AND OLD.claimed_by IS NOT NULL AND OLD.claimed_at IS NOT NULL
    AND julianday(OLD.claimed_at) IS NOT NULL
    AND NEW.claimed_by IS NULL AND NEW.claimed_at IS NULL
    AND OLD.dispatched_at IS NULL AND NEW.dispatched_at IS NULL
    AND NEW.last_error IS NOT NULL AND typeof(NEW.last_error) = 'text'
    AND length(trim(NEW.last_error)) BETWEEN 1 AND 2048
    AND NEW.next_attempt_at IS NOT NULL AND julianday(NEW.next_attempt_at) IS NOT NULL
    AND julianday(NEW.next_attempt_at) >= julianday(OLD.claimed_at) + (1.0 / 86400000.0)
    AND julianday(NEW.next_attempt_at) <= julianday(OLD.claimed_at) + 7300.0
    AND (SELECT COUNT(*) FROM outbox_dispatch_attempts a
         WHERE a.event_id = OLD.id AND a.state = 'open') = 1
    AND EXISTS (SELECT 1 FROM outbox_dispatch_attempts a
                WHERE a.event_id = OLD.id AND a.state = 'open'
                  AND julianday(a.started_at) IS NOT NULL
                  AND julianday(a.started_at) <= julianday('now'))
 )
 OR (
    OLD.status IS 'pending' AND NEW.status IS 'failed'
    AND typeof(NEW.retry_count) = 'integer' AND typeof(OLD.retry_count) = 'integer'
    AND julianday(OLD.claimed_at) IS NOT NULL
    AND (NEW.retry_count = OLD.retry_count + 1
         OR (OLD.retry_count = 2147483647 AND NEW.retry_count = OLD.retry_count))
    AND OLD.claimed_by IS NOT NULL AND OLD.claimed_at IS NOT NULL
    AND NEW.claimed_by IS NULL AND NEW.claimed_at IS NULL
    AND OLD.dispatched_at IS NULL AND NEW.dispatched_at IS NULL
    AND NEW.next_attempt_at IS NULL
    AND NEW.last_error IS NOT NULL AND typeof(NEW.last_error) = 'text'
    AND length(trim(NEW.last_error)) BETWEEN 1 AND 2048
    AND (SELECT COUNT(*) FROM outbox_dispatch_attempts a
         WHERE a.event_id = OLD.id AND a.state = 'open') <= 1
    AND ((SELECT COUNT(*) FROM outbox_dispatch_attempts a
          WHERE a.event_id = OLD.id AND a.state = 'open') = 0
         OR EXISTS (SELECT 1 FROM outbox_dispatch_attempts a
                    WHERE a.event_id = OLD.id AND a.state = 'open'
                      AND julianday(a.started_at) IS NOT NULL
                      AND julianday(a.started_at) <= julianday('now')))
 )
 OR (
    OLD.status IS 'pending' AND NEW.status IS 'dispatched'
    AND NEW.retry_count IS OLD.retry_count
    AND OLD.dispatched_at IS NULL AND NEW.dispatched_at IS NOT NULL
    AND julianday(NEW.dispatched_at) IS NOT NULL
    AND julianday(OLD.created_at) IS NOT NULL
    AND julianday(NEW.dispatched_at) >= julianday(OLD.created_at)
    AND julianday(NEW.dispatched_at) <= julianday('now')
    AND NEW.claimed_by IS NULL AND NEW.claimed_at IS NULL
    AND NEW.last_error IS NULL AND NEW.next_attempt_at IS NULL
    AND (
        (OLD.claimed_by IS NOT NULL AND OLD.claimed_at IS NOT NULL
         AND julianday(OLD.claimed_at) IS NOT NULL
         AND (SELECT COUNT(*) FROM outbox_dispatch_attempts a
              WHERE a.event_id = OLD.id AND a.state = 'open') = 1
         AND EXISTS (SELECT 1 FROM outbox_dispatch_attempts a
                     WHERE a.event_id = OLD.id AND a.state = 'open'
                       AND (a.claim_token = OLD.claimed_by /* BROKER_RECOVERY_PREDICATE */)
                       AND julianday(a.started_at) <= julianday(NEW.dispatched_at)))
        OR
        (OLD.claimed_by IS NULL AND OLD.claimed_at IS NULL
         AND NOT EXISTS (SELECT 1 FROM outbox_dispatch_attempts a
                         WHERE a.event_id = OLD.id AND a.state = 'open'))
    )
 )
 OR (
    OLD.status IS 'failed' AND NEW.status IS 'pending'
    AND OLD.retry_count > 0 AND typeof(NEW.retry_count) = 'integer' AND NEW.retry_count IS 0
    AND OLD.claimed_by IS NULL AND OLD.claimed_at IS NULL
    AND NEW.claimed_by IS NULL AND NEW.claimed_at IS NULL
    AND OLD.dispatched_at IS NULL AND NEW.dispatched_at IS NULL
    AND OLD.next_attempt_at IS NULL AND NEW.next_attempt_at IS NULL
    AND NEW.last_error IS NULL
    AND NOT EXISTS (SELECT 1 FROM outbox_dispatch_attempts a
                    WHERE a.event_id = OLD.id AND a.state = 'open')
 )
)
BEGIN SELECT RAISE(ABORT, 'invalid outbox event state transition'); END;
"#;

/// Protect the canonical event identity, including SQLite implicit REPLACE.
/// This is deliberately independent of the configurable retention age window.
pub async fn create_outbox_event_envelope_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let nested = SchemaManager::new(&txn);
    let manager = &nested;
    let db = manager.get_connection();
    match manager.get_database_backend() {
        DbBackend::Postgres => {
            // The same registry -> event order as retention. Fail fast if
            // deployment did not drain all relevant transactions.
            db.execute_unprepared(
                "LOCK TABLE sys_event_consumers, sys_events IN SHARE ROW EXCLUSIVE MODE NOWAIT",
            )
            .await?;
            drop_outbox_event_envelope_integrity(manager).await?;
            let scoped = manager
                .has_column("sys_event_consumers", "route_key")
                .await?;
            db.execute_unprepared(&render_consumer_route_guards(
                POSTGRES_EVENT_ENVELOPE_GUARD,
                scoped,
            ))
            .await?;
            db.execute_unprepared("CREATE TRIGGER outbox_event_envelope_guard BEFORE UPDATE OR DELETE ON sys_events FOR EACH ROW EXECUTE FUNCTION outbox_guard_event_envelope()").await?;
        }
        DbBackend::Sqlite => {
            db.execute_unprepared("UPDATE sys_events SET retry_count = retry_count WHERE 1 = 0")
                .await?;
            drop_outbox_event_envelope_integrity(manager).await?;
            let scoped = manager
                .has_column("sys_event_consumers", "route_key")
                .await?;
            db.execute_unprepared(&render_consumer_route_guards(
                SQLITE_EVENT_ENVELOPE_GUARDS,
                scoped,
            ))
            .await?;
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox envelope backend".into(),
            ));
        }
    }
    txn.commit().await
}

/// Enforces the canonical pending -> claimed -> delivered/retry/DLQ state graph.
pub async fn create_outbox_event_state_integrity(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    install_outbox_event_state_integrity(manager, false).await
}

/// Allow a reclaimed broker-only attempt to settle from durable primary
/// acceptance predating the new claim. Route admission remains runtime-owned.
pub async fn create_outbox_broker_recovery_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    install_outbox_event_state_integrity(manager, true).await
}

pub async fn drop_outbox_broker_recovery_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    install_outbox_event_state_integrity(manager, false).await
}

const POSTGRES_BROKER_RECOVERY_PREFLIGHT: &str = r#"
    IF OLD.status = 'pending' AND NEW.status = 'dispatched'
       AND OLD.claimed_by IS NOT NULL AND OLD.claimed_at IS NOT NULL
       AND open_attempt_count = 1 AND open_attempt_token IS DISTINCT FROM OLD.claimed_by THEN
        EXECUTE format('LOCK TABLE %I.outbox_delivery_checkpoints IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
        SELECT EXISTS (
            SELECT 1 FROM outbox_delivery_checkpoints c WHERE c.event_id = OLD.id
              AND c.local_required = false AND c.primary_confirmed_at >= OLD.created_at
              AND c.primary_confirmed_at >= open_attempt_started_at
              AND c.primary_confirmed_at <= OLD.claimed_at
              AND c.primary_confirmed_at <= NEW.dispatched_at
        ) INTO broker_only_confirmed;
    END IF;
"#;

const SQLITE_BROKER_RECOVERY_PREDICATE: &str = r#"
    OR EXISTS (SELECT 1 FROM outbox_delivery_checkpoints c WHERE c.event_id = OLD.id
        AND c.local_required IS 0 AND julianday(c.primary_confirmed_at) >= julianday(OLD.created_at)
        AND julianday(c.primary_confirmed_at) >= julianday(a.started_at)
        AND julianday(c.primary_confirmed_at) <= julianday(OLD.claimed_at)
        AND julianday(c.primary_confirmed_at) <= julianday(NEW.dispatched_at))
"#;

async fn install_outbox_event_state_integrity(
    manager: &SchemaManager<'_>,
    broker_recovery: bool,
) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let nested = SchemaManager::new(&txn);
    let manager = &nested;
    let db = manager.get_connection();
    match manager.get_database_backend() {
        DbBackend::Postgres => {
            // Replacing a trigger requires ACCESS EXCLUSIVE. Reserve it
            // explicitly rather than waiting on a later relation upgrade.
            db.execute_unprepared("LOCK TABLE sys_events IN ACCESS EXCLUSIVE MODE NOWAIT")
                .await?;
            drop_outbox_event_state_integrity(manager).await?;
            let sql = POSTGRES_EVENT_STATE_GUARD.replace(
                "/* BROKER_RECOVERY_PREFLIGHT */",
                if broker_recovery {
                    POSTGRES_BROKER_RECOVERY_PREFLIGHT
                } else {
                    ""
                },
            );
            db.execute_unprepared(&sql).await?;
            db.execute_unprepared("CREATE TRIGGER outbox_event_state_guard BEFORE INSERT OR UPDATE ON sys_events FOR EACH ROW EXECUTE FUNCTION outbox_guard_event_state()").await?;
        }
        DbBackend::Sqlite => {
            db.execute_unprepared("UPDATE sys_events SET retry_count = retry_count WHERE 1 = 0")
                .await?;
            drop_outbox_event_state_integrity(manager).await?;
            let sql = SQLITE_EVENT_STATE_GUARDS.replace(
                "/* BROKER_RECOVERY_PREDICATE */",
                if broker_recovery {
                    SQLITE_BROKER_RECOVERY_PREDICATE
                } else {
                    ""
                },
            );
            db.execute_unprepared(&sql).await?;
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox event state backend".into(),
            ));
        }
    }
    txn.commit().await
}

async fn drop_outbox_event_state_integrity(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let statements: &[&str] = match manager.get_database_backend() {
        DbBackend::Postgres => &[
            "DROP TRIGGER IF EXISTS outbox_event_state_guard ON sys_events",
            "DROP FUNCTION IF EXISTS outbox_guard_event_state()",
        ],
        DbBackend::Sqlite => &[
            "DROP TRIGGER IF EXISTS outbox_event_state_insert_guard",
            "DROP TRIGGER IF EXISTS outbox_event_state_update_guard",
        ],
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox event state backend".into(),
            ));
        }
    };
    for sql in statements {
        manager.get_connection().execute_unprepared(sql).await?;
    }
    Ok(())
}

async fn drop_outbox_event_envelope_integrity(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let statements: &[&str] = match manager.get_database_backend() {
        DbBackend::Postgres => &[
            "DROP TRIGGER IF EXISTS outbox_event_envelope_guard ON sys_events",
            "DROP FUNCTION IF EXISTS outbox_guard_event_envelope()",
        ],
        DbBackend::Sqlite => &[
            "DROP TRIGGER IF EXISTS outbox_event_insert_identity_guard",
            "DROP TRIGGER IF EXISTS outbox_event_envelope_guard",
            "DROP TRIGGER IF EXISTS outbox_event_retention_guard",
            "DROP INDEX IF EXISTS uq_sys_events_uuid_identity",
        ],
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox envelope backend".into(),
            ));
        }
    };
    for sql in statements {
        manager.get_connection().execute_unprepared(sql).await?;
    }
    Ok(())
}

const POSTGRES_EVENT_IDENTITY_AUTHORITY: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_reserved_identity() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE source_id uuid;
BEGIN
    IF TG_OP <> 'INSERT' THEN
        RAISE EXCEPTION 'outbox event identity reservation is permanent' USING ERRCODE = '23514';
    END IF;
    -- A reservation is only created for a source that exists in this
    -- transaction. Canonical insertion already owns the source row.
    EXECUTE format('SELECT id FROM %I.sys_events WHERE id = $1 FOR KEY SHARE NOWAIT', TG_TABLE_SCHEMA)
        INTO source_id USING NEW.event_id;
    IF source_id IS NULL THEN
        RAISE EXCEPTION 'outbox event identity reservation requires its source' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $body$;

CREATE OR REPLACE FUNCTION outbox_reserve_event_identity() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE
    affected bigint;
    saved uuid;
BEGIN
    -- AFTER INSERT runs only for the winning physical source insertion.
    -- A unique reservation conflict also fences stale transaction snapshots.
    EXECUTE format('INSERT INTO %I.outbox_event_identities (event_id) VALUES ($1)', TG_TABLE_SCHEMA)
        USING NEW.id;
    GET DIAGNOSTICS affected = ROW_COUNT;
    EXECUTE format('SELECT event_id FROM %I.outbox_event_identities WHERE event_id = $1', TG_TABLE_SCHEMA)
        INTO saved USING NEW.id;
    IF affected <> 1 OR saved IS DISTINCT FROM NEW.id THEN
        RAISE EXCEPTION 'outbox event identity reservation readback mismatch' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $body$;

CREATE OR REPLACE FUNCTION outbox_require_reserved_identity() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE saved uuid;
BEGIN
    EXECUTE format('SELECT event_id FROM %I.outbox_event_identities WHERE event_id = $1', TG_TABLE_SCHEMA)
        INTO saved USING OLD.id;
    IF saved IS DISTINCT FROM OLD.id THEN
        RAISE EXCEPTION 'outbox event identity reservation is missing' USING ERRCODE = '23514';
    END IF;
    RETURN OLD;
END $body$;

CREATE TRIGGER outbox_event_identity_permanent BEFORE INSERT OR UPDATE OR DELETE ON outbox_event_identities
FOR EACH ROW EXECUTE FUNCTION outbox_guard_reserved_identity();
CREATE TRIGGER outbox_event_identity_no_truncate BEFORE TRUNCATE ON outbox_event_identities
FOR EACH STATEMENT EXECUTE FUNCTION outbox_guard_reserved_identity();
CREATE TRIGGER outbox_event_identity_reserve AFTER INSERT ON sys_events
FOR EACH ROW EXECUTE FUNCTION outbox_reserve_event_identity();
CREATE TRIGGER outbox_event_identity_require BEFORE DELETE ON sys_events
FOR EACH ROW EXECUTE FUNCTION outbox_require_reserved_identity();
"#;

const SQLITE_EVENT_IDENTITY_AUTHORITY: &str = r#"
CREATE TRIGGER outbox_event_identity_no_update BEFORE UPDATE ON outbox_event_identities
BEGIN SELECT RAISE(ABORT, 'outbox event identity reservation is permanent'); END;
CREATE TRIGGER outbox_event_identity_no_delete BEFORE DELETE ON outbox_event_identities
BEGIN SELECT RAISE(ABORT, 'outbox event identity reservation is permanent'); END;
CREATE TRIGGER outbox_event_identity_insert_guard BEFORE INSERT ON outbox_event_identities
BEGIN
    -- Explicit ABORT also defeats an outer INSERT OR REPLACE/IGNORE.
    SELECT CASE WHEN EXISTS (SELECT 1 FROM outbox_event_identities WHERE event_id = NEW.event_id)
        THEN RAISE(ABORT, 'outbox event identity is already reserved') END;
    SELECT CASE WHEN NOT EXISTS (SELECT 1 FROM sys_events e WHERE replace(replace(replace(replace(lower(CASE WHEN typeof(e.id) = 'blob' THEN hex(e.id) ELSE CAST(e.id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') = NEW.event_id)
        THEN RAISE(ABORT, 'outbox event identity reservation requires its source') END;
END;
CREATE TRIGGER outbox_event_identity_reserve AFTER INSERT ON sys_events
BEGIN
    INSERT INTO outbox_event_identities (event_id) VALUES (replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.id) = 'blob' THEN hex(NEW.id) ELSE CAST(NEW.id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', ''));
    SELECT CASE WHEN changes() <> 1 OR NOT EXISTS (
        SELECT 1 FROM outbox_event_identities WHERE event_id = replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.id) = 'blob' THEN hex(NEW.id) ELSE CAST(NEW.id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '')
    ) THEN RAISE(ABORT, 'outbox event identity reservation readback mismatch') END;
END;
CREATE TRIGGER outbox_event_identity_require BEFORE DELETE ON sys_events
WHEN NOT EXISTS (SELECT 1 FROM outbox_event_identities WHERE event_id = replace(replace(replace(replace(lower(CASE WHEN typeof(OLD.id) = 'blob' THEN hex(OLD.id) ELSE CAST(OLD.id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', ''))
BEGIN SELECT RAISE(ABORT, 'outbox event identity reservation is missing'); END;
"#;

/// Permanent UUID-only evidence. No foreign key/cascade to the retained
/// source row: the reservation must survive lawful source pruning.
pub async fn create_outbox_event_identity_authority(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let nested = SchemaManager::new(&txn);
    let backend = nested.get_database_backend();
    match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared("LOCK TABLE sys_events IN SHARE ROW EXCLUSIVE MODE NOWAIT")
                .await?;
        }
        DbBackend::Sqlite => {
            txn.execute_unprepared("UPDATE sys_events SET retry_count = retry_count WHERE 1 = 0")
                .await?;
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox identity authority backend".into(),
            ));
        }
    }
    let key = match backend {
        DbBackend::Postgres => "id",
        DbBackend::Sqlite => {
            "replace(replace(replace(replace(lower(CASE WHEN typeof(id) = 'blob' THEN hex(id) ELSE CAST(id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '')"
        }
        _ => unreachable!(),
    };
    if !nested.has_table("outbox_event_identities").await? {
        let ddl = match backend {
            DbBackend::Postgres => {
                "CREATE TABLE outbox_event_identities (event_id UUID PRIMARY KEY CHECK (event_id <> '00000000-0000-0000-0000-000000000000'::uuid))"
            }
            DbBackend::Sqlite => {
                "CREATE TABLE outbox_event_identities (event_id TEXT PRIMARY KEY NOT NULL CHECK (typeof(event_id) = 'text' AND length(event_id) = 32 AND event_id NOT GLOB '*[^0-9a-f]*' AND event_id <> '00000000000000000000000000000000')) WITHOUT ROWID"
            }
            _ => unreachable!(),
        };
        txn.execute_unprepared(ddl).await?;
        // Historical rows still present are reserved atomically. Previously
        // pruned identities are unknowable; never invent missing history.
        txn.execute_unprepared(&format!(
            "INSERT INTO outbox_event_identities (event_id) SELECT {key} FROM sys_events"
        ))
        .await?;
    }
    // Reinstallation must not silently recreate missing live reservations.
    let row = txn.query_one_raw(Statement::from_string(backend, format!(
        "SELECT COUNT(*) AS missing FROM sys_events WHERE NOT EXISTS (SELECT 1 FROM outbox_event_identities a WHERE a.event_id = {key})"
    ))).await?.ok_or_else(|| DbErr::Migration("outbox identity authority validation unavailable".into()))?;
    if row.try_get::<i64>("", "missing")? != 0 {
        return Err(DbErr::Migration(
            "missing live outbox identity reservation; offline recovery required".into(),
        ));
    }
    drop_outbox_event_identity_guards(&nested).await?;
    txn.execute_unprepared(match backend {
        DbBackend::Postgres => POSTGRES_EVENT_IDENTITY_AUTHORITY,
        DbBackend::Sqlite => SQLITE_EVENT_IDENTITY_AUTHORITY,
        _ => unreachable!(),
    })
    .await?;
    txn.commit().await
}

const POSTGRES_REPLAY_GENERATION_GUARD: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_replay_generation() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
BEGIN
    IF NEW.replay_generation IS NULL OR NEW.replay_generation < 0 THEN
        RAISE EXCEPTION 'invalid outbox replay generation' USING ERRCODE = '23514';
    END IF;
    IF TG_OP = 'INSERT' THEN
        IF NEW.replay_generation <> 0 THEN
            RAISE EXCEPTION 'outbox replay generation must start at zero' USING ERRCODE = '23514';
        END IF;
    ELSIF OLD.status = 'failed' AND NEW.status = 'pending' THEN
        IF OLD.replay_generation = 9223372036854775807 THEN
            RAISE EXCEPTION 'outbox replay generation exhausted' USING ERRCODE = '23514';
        END IF;
        IF NEW.replay_generation <> OLD.replay_generation + 1 THEN
            RAISE EXCEPTION 'outbox replay must advance generation exactly once' USING ERRCODE = '23514';
        END IF;
    ELSIF NEW.replay_generation IS DISTINCT FROM OLD.replay_generation THEN
        RAISE EXCEPTION 'outbox replay generation is immutable outside replay' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $body$;
CREATE TRIGGER outbox_replay_generation_guard BEFORE INSERT OR UPDATE ON sys_events
FOR EACH ROW EXECUTE FUNCTION outbox_guard_replay_generation();
"#;

const SQLITE_REPLAY_GENERATION_GUARDS: &str = r#"
CREATE TRIGGER outbox_replay_generation_insert_guard BEFORE INSERT ON sys_events
WHEN typeof(NEW.replay_generation) <> 'integer' OR NEW.replay_generation <> 0
BEGIN SELECT RAISE(ABORT, 'outbox replay generation must start at zero'); END;
CREATE TRIGGER outbox_replay_generation_update_guard BEFORE UPDATE ON sys_events
WHEN typeof(NEW.replay_generation) <> 'integer' OR NEW.replay_generation < 0
 OR (OLD.status = 'failed' AND NEW.status = 'pending'
     AND (OLD.replay_generation = 9223372036854775807
          OR NEW.replay_generation <> OLD.replay_generation + 1))
 OR (NOT (OLD.status = 'failed' AND NEW.status = 'pending')
     AND NEW.replay_generation IS NOT OLD.replay_generation)
BEGIN SELECT RAISE(ABORT, 'invalid outbox replay generation transition'); END;
"#;

/// Independent from the resettable retry counter. A replay consumes one
/// generation in the source row; permanent event UUID reservations prevent
/// reusing that source identity after retention.
pub async fn create_outbox_replay_generation_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let nested = SchemaManager::new(&txn);
    let backend = nested.get_database_backend();
    match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared("LOCK TABLE sys_events IN ACCESS EXCLUSIVE MODE NOWAIT")
                .await?;
        }
        DbBackend::Sqlite => {
            txn.execute_unprepared("UPDATE sys_events SET retry_count = retry_count WHERE 1 = 0")
                .await?;
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox replay generation backend".into(),
            ));
        }
    }
    if !nested.has_column("sys_events", "replay_generation").await? {
        // Establish the initial generation for existing live rows. Historical
        // cycle counts cannot be reconstructed from resettable retry budgets.
        txn.execute_unprepared("ALTER TABLE sys_events ADD COLUMN replay_generation BIGINT NOT NULL DEFAULT 0 CHECK (replay_generation >= 0)").await?;
    }
    drop_outbox_replay_generation_integrity(&nested).await?;
    txn.execute_unprepared(match backend {
        DbBackend::Postgres => POSTGRES_REPLAY_GENERATION_GUARD,
        DbBackend::Sqlite => SQLITE_REPLAY_GENERATION_GUARDS,
        _ => unreachable!(),
    })
    .await?;
    txn.commit().await
}

async fn drop_outbox_replay_generation_integrity(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let db = manager.get_connection();
    let statements: &[&str] = match manager.get_database_backend() {
        DbBackend::Postgres => &[
            "DROP TRIGGER IF EXISTS outbox_replay_generation_guard ON sys_events",
            "DROP FUNCTION IF EXISTS outbox_guard_replay_generation()",
        ],
        DbBackend::Sqlite => &[
            "DROP TRIGGER IF EXISTS outbox_replay_generation_insert_guard",
            "DROP TRIGGER IF EXISTS outbox_replay_generation_update_guard",
        ],
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox replay generation backend".into(),
            ));
        }
    };
    for sql in statements {
        db.execute_unprepared(sql).await?;
    }
    Ok(())
}

const POSTGRES_DLQ_REPLAY_AUDIT_GUARD: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_dlq_replay_audit() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE witness uuid;
BEGIN
    IF TG_OP <> 'INSERT' THEN
        RAISE EXCEPTION 'outbox DLQ replay audit is append-only' USING ERRCODE = '23514';
    END IF;
    EXECUTE format('LOCK TABLE %I.owner_operation_receipts, %I.sys_events IN ROW SHARE MODE NOWAIT', TG_TABLE_SCHEMA, TG_TABLE_SCHEMA);
    EXECUTE format('SELECT id FROM %I.owner_operation_receipts WHERE id = $1::uuid AND tenant_id = $2::uuid AND owner_slug = ''outbox'' AND operation = ''dlq-replay'' AND status = ''processing'' FOR UPDATE NOWAIT', TG_TABLE_SCHEMA)
        INTO witness USING NEW.operation_id, NEW.tenant_id;
    IF witness IS NULL THEN
        RAISE EXCEPTION 'outbox replay audit requires processing receipt' USING ERRCODE = '23514';
    END IF;
    EXECUTE format('SELECT id FROM %I.sys_events WHERE id = $1::uuid AND (tenant_id = $2::uuid OR (tenant_id IS NULL AND (CASE WHEN payload->''tenant_id'' IS NOT NULL THEN payload->>''tenant_id'' ELSE payload->''event''->>''tenant_id'' END) = $2::text)) AND status = ''pending'' AND claimed_by IS NULL AND claimed_at IS NULL AND replay_generation = $3 + 1 FOR UPDATE NOWAIT', TG_TABLE_SCHEMA)
        INTO witness USING NEW.event_id, NEW.tenant_id, NEW.replay_generation;
    IF witness IS NULL THEN
        RAISE EXCEPTION 'outbox replay audit requires the requeued source generation' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $body$;
CREATE TRIGGER outbox_dlq_replay_audit_guard BEFORE INSERT OR UPDATE OR DELETE ON outbox_dlq_replay_audit
FOR EACH ROW EXECUTE FUNCTION outbox_guard_dlq_replay_audit();
CREATE TRIGGER outbox_dlq_replay_audit_no_truncate BEFORE TRUNCATE ON outbox_dlq_replay_audit
FOR EACH STATEMENT EXECUTE FUNCTION outbox_guard_dlq_replay_audit();
"#;

const SQLITE_DLQ_REPLAY_AUDIT_GUARDS: &str = r#"
CREATE TRIGGER outbox_dlq_replay_audit_no_update BEFORE UPDATE ON outbox_dlq_replay_audit
BEGIN SELECT RAISE(ABORT, 'outbox DLQ replay audit is append-only'); END;
CREATE TRIGGER outbox_dlq_replay_audit_no_delete BEFORE DELETE ON outbox_dlq_replay_audit
BEGIN SELECT RAISE(ABORT, 'outbox DLQ replay audit is append-only'); END;
CREATE TRIGGER outbox_dlq_replay_audit_insert_guard BEFORE INSERT ON outbox_dlq_replay_audit
BEGIN
    SELECT CASE WHEN EXISTS (SELECT 1 FROM outbox_dlq_replay_audit
        WHERE operation_id = NEW.operation_id OR (event_id = NEW.event_id AND replay_generation = NEW.replay_generation))
        THEN RAISE(ABORT, 'outbox replay audit identity already exists') END;
    SELECT CASE WHEN NOT EXISTS (SELECT 1 FROM owner_operation_receipts r
        WHERE replace(lower(CASE WHEN typeof(r.id) = 'blob' THEN hex(r.id) ELSE CAST(r.id AS TEXT) END), '-', '') = replace(NEW.operation_id, '-', '')
          AND replace(lower(CASE WHEN typeof(r.tenant_id) = 'blob' THEN hex(r.tenant_id) ELSE CAST(r.tenant_id AS TEXT) END), '-', '') = replace(NEW.tenant_id, '-', '')
          AND r.owner_slug = 'outbox' AND r.operation = 'dlq-replay' AND r.status = 'processing')
        THEN RAISE(ABORT, 'outbox replay audit requires processing receipt') END;
    SELECT CASE WHEN NOT EXISTS (SELECT 1 FROM sys_events e
        WHERE replace(lower(CASE WHEN typeof(e.id) = 'blob' THEN hex(e.id) ELSE CAST(e.id AS TEXT) END), '-', '') = replace(NEW.event_id, '-', '')
          AND (replace(lower(CASE WHEN typeof(e.tenant_id) = 'blob' THEN hex(e.tenant_id) ELSE CAST(e.tenant_id AS TEXT) END), '-', '') = replace(NEW.tenant_id, '-', '')
            OR (e.tenant_id IS NULL AND (CASE WHEN json_type(e.payload, '$.tenant_id') IS NOT NULL THEN json_extract(e.payload, '$.tenant_id') ELSE json_extract(e.payload, '$.event.tenant_id') END) = NEW.tenant_id))
          AND e.status = 'pending' AND e.claimed_by IS NULL AND e.claimed_at IS NULL
          AND e.replay_generation = NEW.replay_generation + 1)
        THEN RAISE(ABORT, 'outbox replay audit requires the requeued source generation') END;
END;
"#;

/// Permanent successful operator-command evidence, independent of both
/// event and receipt retention. Canonical textual UUIDs fence SQLite aliases.
pub async fn create_outbox_dlq_replay_audit(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let nested = SchemaManager::new(&txn);
    let backend = nested.get_database_backend();
    match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared("LOCK TABLE owner_operation_receipts, sys_events IN SHARE ROW EXCLUSIVE MODE NOWAIT").await?;
        }
        DbBackend::Sqlite => {
            txn.execute_unprepared("UPDATE sys_events SET retry_count = retry_count WHERE 1 = 0")
                .await?;
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox replay audit backend".into(),
            ));
        }
    }
    let uuid_check = |column: &str| match backend {
        DbBackend::Postgres => format!(
            "{column} ~ '^[0-9a-f]{{8}}-[0-9a-f]{{4}}-[0-9a-f]{{4}}-[0-9a-f]{{4}}-[0-9a-f]{{12}}$' AND {column} <> '00000000-0000-0000-0000-000000000000'"
        ),
        DbBackend::Sqlite => format!(
            "typeof({column}) = 'text' AND length({column}) = 36 AND substr({column},9,1) = '-' AND substr({column},14,1) = '-' AND substr({column},19,1) = '-' AND substr({column},24,1) = '-' AND length(replace({column},'-','')) = 32 AND replace({column},'-','') NOT GLOB '*[^0-9a-f]*' AND {column} <> '00000000-0000-0000-0000-000000000000'"
        ),
        _ => unreachable!(),
    };
    let integer_check = if backend == DbBackend::Sqlite {
        " AND typeof(replay_generation) = 'integer' AND typeof(recorded_at_ms) = 'integer'"
    } else {
        ""
    };
    txn.execute_unprepared(&format!(
        "CREATE TABLE IF NOT EXISTS outbox_dlq_replay_audit (
            operation_id TEXT PRIMARY KEY NOT NULL CHECK ({}),
            event_id TEXT NOT NULL CHECK ({}),
            tenant_id TEXT NOT NULL CHECK ({}),
            actor_id TEXT NOT NULL CHECK ({}),
            client_id TEXT CHECK (client_id IS NULL OR ({})),
            replay_generation BIGINT NOT NULL CHECK (replay_generation >= 0 AND replay_generation < 9223372036854775807),
            recorded_at_ms BIGINT NOT NULL CHECK (recorded_at_ms >= 0),
            CHECK (replay_generation >= 0{integer_check}),
            UNIQUE (event_id, replay_generation)
        )",
        uuid_check("operation_id"), uuid_check("event_id"), uuid_check("tenant_id"),
        uuid_check("actor_id"), uuid_check("client_id")
    )).await?;
    txn.execute_unprepared("CREATE INDEX IF NOT EXISTS idx_outbox_dlq_replay_audit_tenant_time ON outbox_dlq_replay_audit (tenant_id, recorded_at_ms, operation_id)").await?;
    drop_outbox_dlq_replay_audit_guards(&nested).await?;
    txn.execute_unprepared(match backend {
        DbBackend::Postgres => POSTGRES_DLQ_REPLAY_AUDIT_GUARD,
        DbBackend::Sqlite => SQLITE_DLQ_REPLAY_AUDIT_GUARDS,
        _ => unreachable!(),
    })
    .await?;
    txn.commit().await
}

async fn drop_outbox_dlq_replay_audit_guards(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let statements: &[&str] = match manager.get_database_backend() {
        DbBackend::Postgres => &[
            "DROP TRIGGER IF EXISTS outbox_dlq_replay_audit_guard ON outbox_dlq_replay_audit",
            "DROP TRIGGER IF EXISTS outbox_dlq_replay_audit_no_truncate ON outbox_dlq_replay_audit",
            "DROP FUNCTION IF EXISTS outbox_guard_dlq_replay_audit()",
        ],
        DbBackend::Sqlite => &[
            "DROP TRIGGER IF EXISTS outbox_dlq_replay_audit_no_update",
            "DROP TRIGGER IF EXISTS outbox_dlq_replay_audit_no_delete",
            "DROP TRIGGER IF EXISTS outbox_dlq_replay_audit_insert_guard",
        ],
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox replay audit backend".into(),
            ));
        }
    };
    for sql in statements {
        manager.get_connection().execute_unprepared(sql).await?;
    }
    Ok(())
}

async fn drop_outbox_dlq_replay_audit(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    if manager.has_table("outbox_dlq_replay_audit").await? {
        drop_outbox_dlq_replay_audit_guards(manager).await?;
        manager
            .get_connection()
            .execute_unprepared("DROP TABLE outbox_dlq_replay_audit")
            .await?;
    }
    Ok(())
}

async fn drop_outbox_event_identity_guards(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let statements: &[&str] = match manager.get_database_backend() {
        DbBackend::Postgres => &[
            "DROP TRIGGER IF EXISTS outbox_event_identity_reserve ON sys_events",
            "DROP TRIGGER IF EXISTS outbox_event_identity_require ON sys_events",
            "DROP TRIGGER IF EXISTS outbox_event_identity_permanent ON outbox_event_identities",
            "DROP TRIGGER IF EXISTS outbox_event_identity_no_truncate ON outbox_event_identities",
            "DROP FUNCTION IF EXISTS outbox_reserve_event_identity()",
            "DROP FUNCTION IF EXISTS outbox_require_reserved_identity()",
            "DROP FUNCTION IF EXISTS outbox_guard_reserved_identity()",
        ],
        DbBackend::Sqlite => &[
            "DROP TRIGGER IF EXISTS outbox_event_identity_reserve",
            "DROP TRIGGER IF EXISTS outbox_event_identity_require",
            "DROP TRIGGER IF EXISTS outbox_event_identity_insert_guard",
            "DROP TRIGGER IF EXISTS outbox_event_identity_no_update",
            "DROP TRIGGER IF EXISTS outbox_event_identity_no_delete",
        ],
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox identity authority backend".into(),
            ));
        }
    };
    for sql in statements {
        manager.get_connection().execute_unprepared(sql).await?;
    }
    Ok(())
}

async fn drop_outbox_event_identity_authority(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    if manager.has_table("outbox_event_identities").await? {
        drop_outbox_event_identity_guards(manager).await?;
        manager
            .get_connection()
            .execute_unprepared("DROP TABLE outbox_event_identities")
            .await?;
    }
    Ok(())
}

const POSTGRES_RETENTION_POLICY_GUARDS: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_event_retention_policy() RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP <> 'UPDATE' THEN
        RAISE EXCEPTION 'outbox event retention policy singleton cannot be inserted or removed' USING ERRCODE = '23514';
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id
        OR (OLD.delivered_retention_ms IS NOT NULL AND NEW.delivered_retention_ms IS NULL) THEN
        RAISE EXCEPTION 'outbox retention policy cannot change identity or reset binding' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $$;

CREATE OR REPLACE FUNCTION outbox_guard_event_retention_age() RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE
    window_ms BIGINT;
    event_ms NUMERIC;
    now_ms BIGINT;
    floor_ms BIGINT;
BEGIN
    -- A canonical pruner holds this row before taking registry/event locks.
    -- Direct DELETE must not wait in the opposite order.
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'outbox retention age requires READ COMMITTED' USING ERRCODE = '23514';
    END IF;
    SELECT CASE WHEN OLD.status = 'dispatched' THEN delivered_retention_ms
                WHEN OLD.status = 'failed' THEN failed_retention_ms END
        INTO window_ms FROM outbox_event_retention_policy WHERE id = 1 FOR SHARE NOWAIT;
    IF NOT FOUND OR window_ms IS NULL THEN
        RAISE EXCEPTION 'outbox event retention window is not enabled' USING ERRCODE = '23514';
    END IF;
    SELECT high_water_ms INTO floor_ms FROM outbox_temporal_clock WHERE id = 1;
    now_ms := CAST(FLOOR(EXTRACT(EPOCH FROM clock_timestamp()) * 1000) AS BIGINT);
    event_ms := EXTRACT(EPOCH FROM CASE WHEN OLD.status = 'dispatched' THEN OLD.dispatched_at
                                      ELSE OLD.created_at END) * 1000;
    IF floor_ms IS NULL OR now_ms < floor_ms OR event_ms IS NULL
        OR NOT (event_ms <= now_ms - window_ms) THEN
        RAISE EXCEPTION 'outbox event retention age or clock authority is invalid' USING ERRCODE = '23514';
    END IF;
    RETURN OLD;
END $$;
"#;

const SQLITE_RETENTION_POLICY_GUARDS: &str = r#"
CREATE TRIGGER outbox_event_retention_policy_no_insert BEFORE INSERT ON outbox_event_retention_policy
BEGIN SELECT RAISE(ABORT, 'outbox event retention policy singleton cannot be inserted'); END;
CREATE TRIGGER outbox_event_retention_policy_no_delete BEFORE DELETE ON outbox_event_retention_policy
BEGIN SELECT RAISE(ABORT, 'outbox event retention policy singleton cannot be removed'); END;
CREATE TRIGGER outbox_event_retention_policy_guard BEFORE UPDATE ON outbox_event_retention_policy
WHEN NEW.id IS NOT OLD.id OR NEW.rowid IS NOT OLD.rowid
 OR (OLD.delivered_retention_ms IS NOT NULL AND NEW.delivered_retention_ms IS NULL)
 OR (NEW.delivered_retention_ms IS NOT NULL AND typeof(NEW.delivered_retention_ms) <> 'integer')
 OR (NEW.failed_retention_ms IS NOT NULL AND typeof(NEW.failed_retention_ms) <> 'integer')
BEGIN SELECT RAISE(ABORT, 'invalid outbox event retention policy update'); END;

CREATE TRIGGER outbox_event_retention_age_guard BEFORE DELETE ON sys_events
WHEN NOT EXISTS (
    SELECT 1 FROM outbox_event_retention_policy p CROSS JOIN outbox_temporal_clock c
    WHERE p.id = 1 AND c.id = 1 AND p.delivered_retention_ms IS NOT NULL
      AND CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER) >= c.high_water_ms
      AND CAST(ROUND((julianday(CASE WHEN OLD.status = 'dispatched' THEN OLD.dispatched_at
                                    ELSE OLD.created_at END) - 2440587.5) * 86400000) AS INTEGER)
          <= CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)
             - CASE WHEN OLD.status = 'dispatched' THEN p.delivered_retention_ms
                    WHEN OLD.status = 'failed' THEN p.failed_retention_ms END
)
BEGIN SELECT RAISE(ABORT, 'outbox event retention age or clock authority is invalid'); END;
"#;

/// Durable event-retention configuration. NULL delivered window means no
/// pruner has bound the database yet; NULL failed window means DLQ is retained.
/// Existing bindings are never reseeded by standalone schema setup.
pub async fn create_outbox_event_retention_policy(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let nested = SchemaManager::new(&txn);
    let manager = &nested;
    let db = manager.get_connection();
    let backend = manager.get_database_backend();
    if !manager.has_table("outbox_event_retention_policy").await? {
        db.execute_unprepared(
            "CREATE TABLE outbox_event_retention_policy (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                delivered_retention_ms BIGINT CHECK (delivered_retention_ms BETWEEN 1 AND 315360000000),
                failed_retention_ms BIGINT CHECK (failed_retention_ms BETWEEN 1 AND 315360000000),
                CHECK (delivered_retention_ms IS NOT NULL OR failed_retention_ms IS NULL)
            )",
        ).await?;
        db.execute_unprepared("INSERT INTO outbox_event_retention_policy (id) VALUES (1)")
            .await?;
    }
    match backend {
        DbBackend::Postgres => {
            db.execute_unprepared("LOCK TABLE outbox_event_retention_policy, sys_events IN ACCESS EXCLUSIVE MODE NOWAIT").await?;
        }
        DbBackend::Sqlite => {
            db.execute_unprepared("UPDATE outbox_event_retention_policy SET delivered_retention_ms = delivered_retention_ms WHERE id = 1").await?;
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox retention backend".into(),
            ));
        }
    }
    let integer_guard = if backend == DbBackend::Sqlite {
        " AND (delivered_retention_ms IS NULL OR typeof(delivered_retention_ms) = 'integer') AND (failed_retention_ms IS NULL OR typeof(failed_retention_ms) = 'integer')"
    } else {
        ""
    };
    let row = db.query_one_raw(Statement::from_string(backend, format!(
        "SELECT COUNT(*) AS total, COUNT(CASE WHEN id = 1 AND (delivered_retention_ms IS NULL OR delivered_retention_ms BETWEEN 1 AND 315360000000) AND (failed_retention_ms IS NULL OR failed_retention_ms BETWEEN 1 AND 315360000000) AND (delivered_retention_ms IS NOT NULL OR failed_retention_ms IS NULL){integer_guard} THEN 1 END) AS valid FROM outbox_event_retention_policy"
    ))).await?.ok_or_else(|| DbErr::Migration("outbox retention policy validation unavailable".into()))?;
    if row.try_get::<i64>("", "total")? != 1 || row.try_get::<i64>("", "valid")? != 1 {
        return Err(DbErr::Migration(
            "invalid outbox event retention policy singleton; offline recovery required".into(),
        ));
    }
    drop_outbox_event_retention_guards(manager).await?;
    match backend {
        DbBackend::Postgres => {
            db.execute_unprepared(POSTGRES_RETENTION_POLICY_GUARDS)
                .await?;
            for sql in [
                "CREATE TRIGGER outbox_event_retention_policy_guard BEFORE INSERT OR UPDATE OR DELETE ON outbox_event_retention_policy FOR EACH ROW EXECUTE FUNCTION outbox_guard_event_retention_policy()",
                "CREATE TRIGGER outbox_event_retention_policy_no_truncate BEFORE TRUNCATE ON outbox_event_retention_policy FOR EACH STATEMENT EXECUTE FUNCTION outbox_guard_event_retention_policy()",
                "CREATE TRIGGER outbox_event_retention_age_guard BEFORE DELETE ON sys_events FOR EACH ROW EXECUTE FUNCTION outbox_guard_event_retention_age()",
            ] {
                db.execute_unprepared(sql).await?;
            }
        }
        DbBackend::Sqlite => db
            .execute_unprepared(SQLITE_RETENTION_POLICY_GUARDS)
            .await
            .map(|_| ())?,
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox retention backend".into(),
            ));
        }
    }
    txn.commit().await
}

async fn drop_outbox_event_retention_guards(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let statements: &[&str] = match manager.get_database_backend() {
        DbBackend::Postgres => &[
            "DROP TRIGGER IF EXISTS outbox_event_retention_age_guard ON sys_events",
            "DROP TRIGGER IF EXISTS outbox_event_retention_policy_guard ON outbox_event_retention_policy",
            "DROP TRIGGER IF EXISTS outbox_event_retention_policy_no_truncate ON outbox_event_retention_policy",
            "DROP FUNCTION IF EXISTS outbox_guard_event_retention_age()",
            "DROP FUNCTION IF EXISTS outbox_guard_event_retention_policy()",
        ],
        DbBackend::Sqlite => &[
            "DROP TRIGGER IF EXISTS outbox_event_retention_age_guard",
            "DROP TRIGGER IF EXISTS outbox_event_retention_policy_guard",
            "DROP TRIGGER IF EXISTS outbox_event_retention_policy_no_insert",
            "DROP TRIGGER IF EXISTS outbox_event_retention_policy_no_delete",
        ],
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox retention backend".into(),
            ));
        }
    };
    for sql in statements {
        manager.get_connection().execute_unprepared(sql).await?;
    }
    Ok(())
}

async fn drop_outbox_event_retention_policy(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    if manager.has_table("outbox_event_retention_policy").await? {
        drop_outbox_event_retention_guards(manager).await?;
        manager
            .get_connection()
            .execute_unprepared("DROP TABLE outbox_event_retention_policy")
            .await?;
    }
    Ok(())
}

const POSTGRES_CONSUMER_RECEIPT_GUARDS: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_consumer_registry() RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'TRUNCATE' THEN
        RAISE EXCEPTION 'outbox consumer registry cannot be truncated' USING ERRCODE = '23514';
    ELSIF TG_OP = 'INSERT' THEN
        IF octet_length(NEW.event_type) NOT BETWEEN 1 AND 255
           OR NEW.event_type <> btrim(NEW.event_type, chr(9) || chr(10) || chr(11) || chr(12) || chr(13) || chr(32) || chr(133) || chr(160) || chr(5760) || chr(8192) || chr(8193) || chr(8194) || chr(8195) || chr(8196) || chr(8197) || chr(8198) || chr(8199) || chr(8200) || chr(8201) || chr(8202) || chr(8232) || chr(8233) || chr(8239) || chr(8287) || chr(12288))
           OR octet_length(NEW.consumer_key) NOT BETWEEN 1 AND 128
           OR NEW.consumer_key <> btrim(NEW.consumer_key, chr(9) || chr(10) || chr(11) || chr(12) || chr(13) || chr(32) || chr(133) || chr(160) || chr(5760) || chr(8192) || chr(8193) || chr(8194) || chr(8195) || chr(8196) || chr(8197) || chr(8198) || chr(8199) || chr(8200) || chr(8201) || chr(8202) || chr(8232) || chr(8233) || chr(8239) || chr(8287) || chr(12288)) THEN
            RAISE EXCEPTION 'invalid outbox consumer registration identity' USING ERRCODE = '23514';
        END IF;
        RETURN NEW;
    ELSIF TG_OP = 'UPDATE' THEN
        RAISE EXCEPTION 'outbox consumer registration is immutable; retire only after drain' USING ERRCODE = '23514';
    ELSIF TG_OP = 'DELETE' THEN
        IF current_setting('transaction_isolation') <> 'read committed' THEN
            RAISE EXCEPTION 'outbox consumer retirement requires READ COMMITTED' USING ERRCODE = '23514';
        END IF;
        -- Registry -> event is the canonical retirement order. A direct
        -- DELETE must fail fast rather than wait while holding the registry.
        LOCK TABLE sys_events IN SHARE MODE NOWAIT;
        /* LOCK_ROUTE_FOR_RETIRE */
        IF EXISTS (
            SELECT 1 FROM sys_events e
            WHERE e.event_type = OLD.event_type
              /* ROUTE_RETIRE */
              AND NOT EXISTS (
                  SELECT 1 FROM sys_event_consumer_receipts r
                  WHERE r.outbox_event_id = e.id
                    AND r.consumer_key = OLD.consumer_key
                    AND r.event_type = e.event_type
              )
        ) THEN
            RAISE EXCEPTION 'outbox consumer still has unacknowledged events' USING ERRCODE = '23514';
        END IF;
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'unsupported outbox consumer registry operation' USING ERRCODE = '23514';
END $$;

CREATE OR REPLACE FUNCTION outbox_guard_consumer_receipt() RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'TRUNCATE' THEN
        RAISE EXCEPTION 'outbox consumer receipts cannot be truncated' USING ERRCODE = '23514';
    ELSIF TG_OP = 'INSERT' THEN
        IF octet_length(NEW.consumer_key) NOT BETWEEN 1 AND 128
           OR NEW.consumer_key <> btrim(NEW.consumer_key, chr(9) || chr(10) || chr(11) || chr(12) || chr(13) || chr(32) || chr(133) || chr(160) || chr(5760) || chr(8192) || chr(8193) || chr(8194) || chr(8195) || chr(8196) || chr(8197) || chr(8198) || chr(8199) || chr(8200) || chr(8201) || chr(8202) || chr(8232) || chr(8233) || chr(8239) || chr(8287) || chr(12288))
           OR octet_length(NEW.event_type) NOT BETWEEN 1 AND 255
           OR NEW.event_type <> btrim(NEW.event_type, chr(9) || chr(10) || chr(11) || chr(12) || chr(13) || chr(32) || chr(133) || chr(160) || chr(5760) || chr(8192) || chr(8193) || chr(8194) || chr(8195) || chr(8196) || chr(8197) || chr(8198) || chr(8199) || chr(8200) || chr(8201) || chr(8202) || chr(8232) || chr(8233) || chr(8239) || chr(8287) || chr(12288)) THEN
            RAISE EXCEPTION 'invalid outbox consumer receipt identity' USING ERRCODE = '23514';
        END IF;
        -- Match the canonical ACK order: registry -> source event -> exact
        -- subscription. All late locks are NOWAIT while owner locks are held.
        LOCK TABLE sys_event_consumers IN SHARE MODE NOWAIT;
        PERFORM 1 FROM sys_events
        WHERE id = NEW.outbox_event_id AND event_type = NEW.event_type
        FOR UPDATE NOWAIT;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'outbox consumer receipt has no matching source event' USING ERRCODE = '23514';
        END IF;
        /* LOCK_ROUTE_FOR_RECEIPT */
        PERFORM 1 FROM sys_event_consumers c
        WHERE c.event_type = NEW.event_type AND c.consumer_key = NEW.consumer_key
        /* ROUTE_RECEIPT */
        FOR SHARE NOWAIT;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'outbox consumer receipt has no active subscription' USING ERRCODE = '23514';
        END IF;
        RETURN NEW;
    ELSIF TG_OP = 'UPDATE' THEN
        RAISE EXCEPTION 'outbox consumer receipts are immutable' USING ERRCODE = '23514';
    ELSIF TG_OP = 'DELETE' THEN
        -- The only permitted removal is the FK cascade after the canonical
        -- source event has already been deleted by eligible retention.
        IF EXISTS (SELECT 1 FROM sys_events WHERE id = OLD.outbox_event_id) THEN
            RAISE EXCEPTION 'outbox consumer receipt follows source event retention' USING ERRCODE = '23514';
        END IF;
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'unsupported outbox consumer receipt operation' USING ERRCODE = '23514';
END $$;
"#;

const SQLITE_CONSUMER_RECEIPT_GUARDS: &str = r#"
CREATE TRIGGER outbox_consumer_registry_insert_guard BEFORE INSERT ON sys_event_consumers
BEGIN
    SELECT CASE WHEN typeof(NEW.event_type) <> 'text' OR instr(NEW.event_type, char(0)) <> 0 OR length(CAST(NEW.event_type AS BLOB)) NOT BETWEEN 1 AND 255
        OR NEW.event_type <> trim(NEW.event_type, char(9) || char(10) || char(11) || char(12) || char(13) || char(32) || char(133) || char(160) || char(5760) || char(8192) || char(8193) || char(8194) || char(8195) || char(8196) || char(8197) || char(8198) || char(8199) || char(8200) || char(8201) || char(8202) || char(8232) || char(8233) || char(8239) || char(8287) || char(12288))
        OR typeof(NEW.consumer_key) <> 'text' OR instr(NEW.consumer_key, char(0)) <> 0 OR length(CAST(NEW.consumer_key AS BLOB)) NOT BETWEEN 1 AND 128
        OR NEW.consumer_key <> trim(NEW.consumer_key, char(9) || char(10) || char(11) || char(12) || char(13) || char(32) || char(133) || char(160) || char(5760) || char(8192) || char(8193) || char(8194) || char(8195) || char(8196) || char(8197) || char(8198) || char(8199) || char(8200) || char(8201) || char(8202) || char(8232) || char(8233) || char(8239) || char(8287) || char(12288))
        THEN RAISE(ABORT, 'invalid outbox consumer registration identity') END;
    SELECT CASE WHEN EXISTS (
        SELECT 1 FROM sys_event_consumers c WHERE c.rowid = NEW.rowid
          AND NOT (c.event_type = NEW.event_type AND c.consumer_key = NEW.consumer_key)
        ) THEN RAISE(ABORT, 'outbox consumer row replacement is forbidden') END;
    SELECT CASE WHEN EXISTS (
        SELECT 1 FROM sys_event_consumers c
        WHERE c.event_type = NEW.event_type AND c.consumer_key = NEW.consumer_key
        ) THEN RAISE(IGNORE) END;
END;

CREATE TRIGGER outbox_consumer_registry_update_guard BEFORE UPDATE ON sys_event_consumers
BEGIN SELECT RAISE(ABORT, 'outbox consumer registration is immutable; retire only after drain'); END;

CREATE TRIGGER outbox_consumer_registry_delete_guard BEFORE DELETE ON sys_event_consumers
WHEN EXISTS (
    SELECT 1 FROM sys_events e
    WHERE e.event_type = OLD.event_type
      /* ROUTE_RETIRE */
      AND NOT EXISTS (
          SELECT 1 FROM sys_event_consumer_receipts r
          WHERE r.outbox_event_id = e.id
            AND r.consumer_key = OLD.consumer_key
            AND r.event_type = e.event_type
      )
)
BEGIN SELECT RAISE(ABORT, 'outbox consumer still has unacknowledged events'); END;

CREATE TRIGGER outbox_consumer_receipt_insert_guard BEFORE INSERT ON sys_event_consumer_receipts
BEGIN
    SELECT CASE WHEN typeof(NEW.consumer_key) <> 'text' OR instr(NEW.consumer_key, char(0)) <> 0 OR length(CAST(NEW.consumer_key AS BLOB)) NOT BETWEEN 1 AND 128
        OR NEW.consumer_key <> trim(NEW.consumer_key, char(9) || char(10) || char(11) || char(12) || char(13) || char(32) || char(133) || char(160) || char(5760) || char(8192) || char(8193) || char(8194) || char(8195) || char(8196) || char(8197) || char(8198) || char(8199) || char(8200) || char(8201) || char(8202) || char(8232) || char(8233) || char(8239) || char(8287) || char(12288))
        OR typeof(NEW.event_type) <> 'text' OR instr(NEW.event_type, char(0)) <> 0 OR length(CAST(NEW.event_type AS BLOB)) NOT BETWEEN 1 AND 255
        OR NEW.event_type <> trim(NEW.event_type, char(9) || char(10) || char(11) || char(12) || char(13) || char(32) || char(133) || char(160) || char(5760) || char(8192) || char(8193) || char(8194) || char(8195) || char(8196) || char(8197) || char(8198) || char(8199) || char(8200) || char(8201) || char(8202) || char(8232) || char(8233) || char(8239) || char(8287) || char(12288))
        THEN RAISE(ABORT, 'invalid outbox consumer receipt identity') END;
    SELECT CASE WHEN EXISTS (
        SELECT 1 FROM sys_event_consumer_receipts r WHERE r.rowid = NEW.rowid
          AND NOT (r.outbox_event_id = NEW.outbox_event_id AND r.consumer_key = NEW.consumer_key)
        ) THEN RAISE(ABORT, 'outbox consumer receipt row replacement is forbidden') END;
    SELECT CASE WHEN NOT EXISTS (
        SELECT 1 FROM sys_events e
        WHERE e.id = NEW.outbox_event_id AND e.event_type = NEW.event_type
        ) THEN RAISE(ABORT, 'outbox consumer receipt has no matching source event') END;
    SELECT CASE WHEN NOT EXISTS (
        SELECT 1 FROM sys_event_consumers c
        WHERE c.event_type = NEW.event_type AND c.consumer_key = NEW.consumer_key
        /* ROUTE_RECEIPT */
        ) THEN RAISE(ABORT, 'outbox consumer receipt has no active subscription') END;
    SELECT CASE WHEN EXISTS (
        SELECT 1 FROM sys_event_consumer_receipts r
        WHERE r.outbox_event_id = NEW.outbox_event_id
          AND r.consumer_key = NEW.consumer_key AND r.event_type <> NEW.event_type
        ) THEN RAISE(ABORT, 'outbox consumer receipt conflicts with prior event type') END;
    -- Preserve exact-key idempotency without SQLite REPLACE deleting history.
    SELECT CASE WHEN EXISTS (
        SELECT 1 FROM sys_event_consumer_receipts r
        WHERE r.outbox_event_id = NEW.outbox_event_id AND r.consumer_key = NEW.consumer_key
        ) THEN RAISE(IGNORE) END;
END;

CREATE TRIGGER outbox_consumer_receipt_update_guard BEFORE UPDATE ON sys_event_consumer_receipts
BEGIN SELECT RAISE(ABORT, 'outbox consumer receipts are immutable'); END;

CREATE TRIGGER outbox_consumer_receipt_delete_guard BEFORE DELETE ON sys_event_consumer_receipts
WHEN EXISTS (SELECT 1 FROM sys_events e WHERE e.id = OLD.outbox_event_id)
BEGIN SELECT RAISE(ABORT, 'outbox consumer receipt follows source event retention'); END;
"#;

/// Enforces durable consumer registration and receipt identity at the database
/// boundary. The ACK still represents a trusted owner transaction: a database
/// principal with arbitrary INSERT rights can attest a valid active ACK.
pub async fn create_outbox_consumer_receipt_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let nested = SchemaManager::new(&txn);
    let manager = &nested;
    let db = manager.get_connection();
    let backend = manager.get_database_backend();

    match backend {
        DbBackend::Postgres => {
            db.execute_unprepared(
                "LOCK TABLE sys_event_consumers IN SHARE ROW EXCLUSIVE MODE NOWAIT",
            )
            .await?;
            db.execute_unprepared("LOCK TABLE sys_events IN SHARE ROW EXCLUSIVE MODE NOWAIT")
                .await?;
            db.execute_unprepared(
                "LOCK TABLE sys_event_consumer_receipts IN SHARE ROW EXCLUSIVE MODE NOWAIT",
            )
            .await?;
        }
        DbBackend::Sqlite => {
            db.execute_unprepared(
                "UPDATE sys_event_consumers SET consumer_key = consumer_key WHERE 1 = 0",
            )
            .await?;
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox consumer integrity backend".into(),
            ));
        }
    }

    let invalid = if backend == DbBackend::Postgres {
        "SELECT
            (SELECT COUNT(*) FROM sys_event_consumers c
             WHERE octet_length(c.event_type) NOT BETWEEN 1 AND 255 OR c.event_type <> btrim(c.event_type, chr(9) || chr(10) || chr(11) || chr(12) || chr(13) || chr(32) || chr(133) || chr(160) || chr(5760) || chr(8192) || chr(8193) || chr(8194) || chr(8195) || chr(8196) || chr(8197) || chr(8198) || chr(8199) || chr(8200) || chr(8201) || chr(8202) || chr(8232) || chr(8233) || chr(8239) || chr(8287) || chr(12288))
                OR octet_length(c.consumer_key) NOT BETWEEN 1 AND 128 OR c.consumer_key <> btrim(c.consumer_key, chr(9) || chr(10) || chr(11) || chr(12) || chr(13) || chr(32) || chr(133) || chr(160) || chr(5760) || chr(8192) || chr(8193) || chr(8194) || chr(8195) || chr(8196) || chr(8197) || chr(8198) || chr(8199) || chr(8200) || chr(8201) || chr(8202) || chr(8232) || chr(8233) || chr(8239) || chr(8287) || chr(12288)))
          + (SELECT COUNT(*) FROM sys_event_consumer_receipts r
             LEFT JOIN sys_events e ON e.id = r.outbox_event_id
             WHERE e.id IS NULL OR e.event_type <> r.event_type
                OR octet_length(r.consumer_key) NOT BETWEEN 1 AND 128 OR r.consumer_key <> btrim(r.consumer_key, chr(9) || chr(10) || chr(11) || chr(12) || chr(13) || chr(32) || chr(133) || chr(160) || chr(5760) || chr(8192) || chr(8193) || chr(8194) || chr(8195) || chr(8196) || chr(8197) || chr(8198) || chr(8199) || chr(8200) || chr(8201) || chr(8202) || chr(8232) || chr(8233) || chr(8239) || chr(8287) || chr(12288))
                OR octet_length(r.event_type) NOT BETWEEN 1 AND 255 OR r.event_type <> btrim(r.event_type, chr(9) || chr(10) || chr(11) || chr(12) || chr(13) || chr(32) || chr(133) || chr(160) || chr(5760) || chr(8192) || chr(8193) || chr(8194) || chr(8195) || chr(8196) || chr(8197) || chr(8198) || chr(8199) || chr(8200) || chr(8201) || chr(8202) || chr(8232) || chr(8233) || chr(8239) || chr(8287) || chr(12288))) AS invalid"
    } else {
        "SELECT
            (SELECT COUNT(*) FROM sys_event_consumers c
             WHERE typeof(c.event_type) <> 'text' OR instr(c.event_type, char(0)) <> 0 OR length(CAST(c.event_type AS BLOB)) NOT BETWEEN 1 AND 255 OR c.event_type <> trim(c.event_type, char(9) || char(10) || char(11) || char(12) || char(13) || char(32) || char(133) || char(160) || char(5760) || char(8192) || char(8193) || char(8194) || char(8195) || char(8196) || char(8197) || char(8198) || char(8199) || char(8200) || char(8201) || char(8202) || char(8232) || char(8233) || char(8239) || char(8287) || char(12288))
                OR typeof(c.consumer_key) <> 'text' OR instr(c.consumer_key, char(0)) <> 0 OR length(CAST(c.consumer_key AS BLOB)) NOT BETWEEN 1 AND 128 OR c.consumer_key <> trim(c.consumer_key, char(9) || char(10) || char(11) || char(12) || char(13) || char(32) || char(133) || char(160) || char(5760) || char(8192) || char(8193) || char(8194) || char(8195) || char(8196) || char(8197) || char(8198) || char(8199) || char(8200) || char(8201) || char(8202) || char(8232) || char(8233) || char(8239) || char(8287) || char(12288)))
          + (SELECT COUNT(*) FROM sys_event_consumer_receipts r
             LEFT JOIN sys_events e ON e.id = r.outbox_event_id
             WHERE e.id IS NULL OR e.event_type <> r.event_type
                OR typeof(r.consumer_key) <> 'text' OR instr(r.consumer_key, char(0)) <> 0 OR length(CAST(r.consumer_key AS BLOB)) NOT BETWEEN 1 AND 128 OR r.consumer_key <> trim(r.consumer_key, char(9) || char(10) || char(11) || char(12) || char(13) || char(32) || char(133) || char(160) || char(5760) || char(8192) || char(8193) || char(8194) || char(8195) || char(8196) || char(8197) || char(8198) || char(8199) || char(8200) || char(8201) || char(8202) || char(8232) || char(8233) || char(8239) || char(8287) || char(12288))
                OR typeof(r.event_type) <> 'text' OR instr(r.event_type, char(0)) <> 0 OR length(CAST(r.event_type AS BLOB)) NOT BETWEEN 1 AND 255 OR r.event_type <> trim(r.event_type, char(9) || char(10) || char(11) || char(12) || char(13) || char(32) || char(133) || char(160) || char(5760) || char(8192) || char(8193) || char(8194) || char(8195) || char(8196) || char(8197) || char(8198) || char(8199) || char(8200) || char(8201) || char(8202) || char(8232) || char(8233) || char(8239) || char(8287) || char(12288))) AS invalid"
    };
    let row = db
        .query_one_raw(Statement::from_string(backend, invalid.to_string()))
        .await?
        .ok_or_else(|| {
            DbErr::Migration("outbox consumer integrity validation unavailable".into())
        })?;
    if row.try_get::<i64>("", "invalid")? != 0 {
        return Err(DbErr::Migration(
            "invalid outbox consumer registrations or receipts; offline reconciliation required"
                .into(),
        ));
    }

    let scoped = manager
        .has_column("sys_event_consumers", "route_key")
        .await?;
    drop_outbox_consumer_receipt_integrity(manager).await?;
    match backend {
        DbBackend::Postgres => {
            db.execute_unprepared(&render_consumer_route_guards(
                POSTGRES_CONSUMER_RECEIPT_GUARDS,
                scoped,
            ))
            .await?;
            db.execute_unprepared(
                "CREATE TRIGGER outbox_consumer_registry_guard BEFORE INSERT OR UPDATE OR DELETE ON sys_event_consumers FOR EACH ROW EXECUTE FUNCTION outbox_guard_consumer_registry()"
            ).await?;
            db.execute_unprepared(
                "CREATE TRIGGER outbox_consumer_registry_no_truncate BEFORE TRUNCATE ON sys_event_consumers FOR EACH STATEMENT EXECUTE FUNCTION outbox_guard_consumer_registry()"
            ).await?;
            db.execute_unprepared(
                "CREATE TRIGGER outbox_consumer_receipt_guard BEFORE INSERT OR UPDATE OR DELETE ON sys_event_consumer_receipts FOR EACH ROW EXECUTE FUNCTION outbox_guard_consumer_receipt()"
            ).await?;
            db.execute_unprepared(
                "CREATE TRIGGER outbox_consumer_receipt_no_truncate BEFORE TRUNCATE ON sys_event_consumer_receipts FOR EACH STATEMENT EXECUTE FUNCTION outbox_guard_consumer_receipt()"
            ).await?;
        }
        DbBackend::Sqlite => {
            db.execute_unprepared(&render_consumer_route_guards(
                SQLITE_CONSUMER_RECEIPT_GUARDS,
                scoped,
            ))
            .await?;
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox consumer integrity backend".into(),
            ));
        }
    }
    txn.commit().await
}

/// Removes consumer integrity guards for full standalone schema teardown only.
pub async fn drop_outbox_consumer_receipt_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    let backend = manager.get_database_backend();
    match backend {
        DbBackend::Postgres => {
            if manager.has_table("sys_event_consumer_receipts").await? {
                for sql in [
                    "DROP TRIGGER IF EXISTS outbox_consumer_receipt_guard ON sys_event_consumer_receipts",
                    "DROP TRIGGER IF EXISTS outbox_consumer_receipt_no_truncate ON sys_event_consumer_receipts",
                ] {
                    manager.get_connection().execute_unprepared(sql).await?;
                }
            }
            if manager.has_table("sys_event_consumers").await? {
                for sql in [
                    "DROP TRIGGER IF EXISTS outbox_consumer_registry_guard ON sys_event_consumers",
                    "DROP TRIGGER IF EXISTS outbox_consumer_registry_no_truncate ON sys_event_consumers",
                ] {
                    manager.get_connection().execute_unprepared(sql).await?;
                }
            }
            manager
                .get_connection()
                .execute_unprepared("DROP FUNCTION IF EXISTS outbox_guard_consumer_receipt()")
                .await?;
            manager
                .get_connection()
                .execute_unprepared("DROP FUNCTION IF EXISTS outbox_guard_consumer_registry()")
                .await?;
        }
        DbBackend::Sqlite => {
            for sql in [
                "DROP TRIGGER IF EXISTS outbox_consumer_registry_insert_guard",
                "DROP TRIGGER IF EXISTS outbox_consumer_registry_update_guard",
                "DROP TRIGGER IF EXISTS outbox_consumer_registry_delete_guard",
                "DROP TRIGGER IF EXISTS outbox_consumer_receipt_insert_guard",
                "DROP TRIGGER IF EXISTS outbox_consumer_receipt_update_guard",
                "DROP TRIGGER IF EXISTS outbox_consumer_receipt_delete_guard",
            ] {
                manager.get_connection().execute_unprepared(sql).await?;
            }
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox consumer integrity backend".into(),
            ));
        }
    }
    Ok(())
}

const POSTGRES_OWNER_RECEIPT_GUARDS: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_owner_receipt() RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE
    window_ms BIGINT;
    floor_ms BIGINT;
    now_at TIMESTAMPTZ := clock_timestamp();
BEGIN
    IF TG_OP = 'TRUNCATE' THEN
        RAISE EXCEPTION 'owner receipt history cannot be truncated' USING ERRCODE = '23514';
    ELSIF TG_OP = 'DELETE' THEN
        IF OLD.status NOT IN ('completed', 'failed') OR OLD.completed_at IS NULL
           OR current_setting('transaction_isolation') <> 'read committed' THEN
            RAISE EXCEPTION 'owner receipt deletion requires a terminal receipt and READ COMMITTED' USING ERRCODE = '23514';
        END IF;
        -- Canonical pruners lock policy before receipts. Reverse-order raw
        -- DELETE must fail immediately rather than wait for the policy.
        EXECUTE format('LOCK TABLE %I.outbox_owner_receipt_retention_policy IN ROW SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
        EXECUTE format('SELECT retention_ms FROM %I.outbox_owner_receipt_retention_policy WHERE id = 1 AND bound = 1 FOR SHARE NOWAIT', TG_TABLE_SCHEMA)
            INTO window_ms;
        EXECUTE format('SELECT high_water_ms FROM %I.outbox_temporal_clock WHERE id = 1', TG_TABLE_SCHEMA)
            INTO floor_ms;
        now_at := clock_timestamp();
        IF window_ms IS NULL OR floor_ms IS NULL
           OR floor(extract(epoch FROM now_at) * 1000) < floor_ms
           OR NOT (OLD.completed_at <= now_at - window_ms * interval '1 millisecond') THEN
            RAISE EXCEPTION 'owner receipt retention age or policy is invalid' USING ERRCODE = '23514';
        END IF;
        RETURN OLD;
    END IF;
    IF NOT COALESCE((NEW.id <> '00000000-0000-0000-0000-000000000000'::uuid
    AND NEW.lease_token <> '00000000-0000-0000-0000-000000000000'::uuid
    AND ((NEW.tenant_id IS NULL AND NEW.scope_key = 'platform') OR
         (NEW.tenant_id IS NOT NULL AND NEW.tenant_id <> '00000000-0000-0000-0000-000000000000'::uuid
          AND NEW.scope_key = 'tenant:' || NEW.tenant_id::text))
    AND NEW.request_hash ~ '^[0-9a-f]{64}$'
       AND NEW.status IN ('processing', 'released', 'completed', 'failed')
    AND NEW.created_at IS NOT NULL AND NEW.updated_at IS NOT NULL
    AND NEW.created_at <= NEW.updated_at
    AND (( NEW.status IN ('processing', 'released') AND NEW.response_json IS NULL
          AND NEW.error_json IS NULL AND NEW.completed_at IS NULL)
      OR (NEW.status = 'completed' AND NEW.response_json IS NOT NULL AND NEW.error_json IS NULL
          AND NEW.completed_at IS NOT NULL AND NEW.completed_at = NEW.updated_at)
      OR (NEW.status = 'failed' AND NEW.response_json IS NULL AND NEW.error_json IS NOT NULL
          AND NEW.completed_at IS NOT NULL AND NEW.completed_at = NEW.updated_at))), false) OR NEW.updated_at > now_at THEN
        RAISE EXCEPTION 'invalid owner receipt identity or state' USING ERRCODE = '23514';
    END IF;
    IF TG_OP = 'INSERT' THEN
        IF NEW.status <> 'processing' OR NEW.created_at <> NEW.updated_at THEN
            RAISE EXCEPTION 'owner receipt must start processing' USING ERRCODE = '23514';
        END IF;
        RETURN NEW;
    END IF;
    IF ROW(NEW.id, NEW.tenant_id, NEW.scope_key, NEW.owner_slug, NEW.idempotency_key, NEW.operation, NEW.request_hash, NEW.created_at)
       IS DISTINCT FROM ROW(OLD.id, OLD.tenant_id, OLD.scope_key, OLD.owner_slug, OLD.idempotency_key, OLD.operation, OLD.request_hash, OLD.created_at) THEN
        RAISE EXCEPTION 'owner receipt request identity is immutable' USING ERRCODE = '23514';
    END IF;
    IF ROW(NEW.status, NEW.lease_token, NEW.updated_at, NEW.response_json, NEW.error_json, NEW.completed_at)
       IS NOT DISTINCT FROM ROW(OLD.status, OLD.lease_token, OLD.updated_at, OLD.response_json, OLD.error_json, OLD.completed_at) THEN
        RETURN NEW;
    END IF;
    IF NEW.updated_at < OLD.updated_at THEN
        RAISE EXCEPTION 'owner receipt timestamp cannot regress' USING ERRCODE = '23514';
    END IF;
    IF OLD.status = 'processing' THEN
        IF OLD.updated_at <= now_at AND now_at < OLD.updated_at + interval '5 minutes' THEN
            IF (NEW.status IN ('processing', 'completed', 'failed') AND NEW.lease_token = OLD.lease_token)
               OR (NEW.status = 'released' AND NEW.lease_token <> OLD.lease_token) THEN
                RETURN NEW;
            END IF;
        ELSIF now_at >= OLD.updated_at + interval '5 minutes'
              AND NEW.status = 'processing' AND NEW.lease_token <> OLD.lease_token
              AND NEW.updated_at >= OLD.updated_at + interval '5 minutes' THEN
            RETURN NEW;
        END IF;
    ELSIF OLD.status = 'released' AND NEW.status = 'processing'
          AND NEW.lease_token <> OLD.lease_token THEN
        RETURN NEW;
    END IF;
    RAISE EXCEPTION 'invalid owner receipt transition or expired lease' USING ERRCODE = '23514';
END $$;

CREATE OR REPLACE FUNCTION outbox_guard_owner_receipt_retention_policy() RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP <> 'UPDATE' THEN
        RAISE EXCEPTION 'owner receipt retention singleton cannot be inserted or removed' USING ERRCODE = '23514';
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id OR NEW.bound < OLD.bound THEN
        RAISE EXCEPTION 'owner receipt retention singleton cannot be reset' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $$;
"#;

const SQLITE_OWNER_RECEIPT_GUARDS: &str = r#"
CREATE UNIQUE INDEX IF NOT EXISTS uq_owner_receipt_uuid_identity ON owner_operation_receipts (replace(replace(replace(replace(lower(CASE WHEN typeof(id) = 'blob' THEN hex(id) ELSE CAST(id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', ''));
CREATE TRIGGER outbox_owner_receipt_insert_guard BEFORE INSERT ON owner_operation_receipts
BEGIN
    SELECT CASE WHEN NOT COALESCE((length(replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.id) = 'blob' THEN hex(NEW.id) ELSE CAST(NEW.id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '')) = 32 AND replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.id) = 'blob' THEN hex(NEW.id) ELSE CAST(NEW.id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') NOT GLOB '*[^0-9a-f]*'
    AND replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.id) = 'blob' THEN hex(NEW.id) ELSE CAST(NEW.id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') <> '00000000000000000000000000000000'
    AND length(replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.lease_token) = 'blob' THEN hex(NEW.lease_token) ELSE CAST(NEW.lease_token AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '')) = 32 AND replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.lease_token) = 'blob' THEN hex(NEW.lease_token) ELSE CAST(NEW.lease_token AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') NOT GLOB '*[^0-9a-f]*'
    AND replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.lease_token) = 'blob' THEN hex(NEW.lease_token) ELSE CAST(NEW.lease_token AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') <> '00000000000000000000000000000000'
    AND ((NEW.tenant_id IS NULL AND NEW.scope_key = 'platform') OR
         (NEW.tenant_id IS NOT NULL AND length(replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.tenant_id) = 'blob' THEN hex(NEW.tenant_id) ELSE CAST(NEW.tenant_id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '')) = 32
          AND replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.tenant_id) = 'blob' THEN hex(NEW.tenant_id) ELSE CAST(NEW.tenant_id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') NOT GLOB '*[^0-9a-f]*'
          AND replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.tenant_id) = 'blob' THEN hex(NEW.tenant_id) ELSE CAST(NEW.tenant_id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') <> '00000000000000000000000000000000'
          AND length(NEW.scope_key) = 43 AND substr(NEW.scope_key, 1, 7) = 'tenant:'
          AND replace(substr(NEW.scope_key, 8), '-', '') = replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.tenant_id) = 'blob' THEN hex(NEW.tenant_id) ELSE CAST(NEW.tenant_id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '')
          AND substr(NEW.scope_key, 16, 1) = '-' AND substr(NEW.scope_key, 21, 1) = '-'
          AND substr(NEW.scope_key, 26, 1) = '-' AND substr(NEW.scope_key, 31, 1) = '-'))
    AND typeof(NEW.request_hash) = 'text' AND length(NEW.request_hash) = 64
    AND NEW.request_hash NOT GLOB '*[^0-9a-f]*'
       AND NEW.status IN ('processing', 'released', 'completed', 'failed')
    AND NEW.created_at IS NOT NULL AND NEW.updated_at IS NOT NULL
    AND julianday(NEW.created_at) IS NOT NULL AND julianday(NEW.updated_at) IS NOT NULL AND CAST(ROUND((julianday(NEW.created_at) - 2440587.5) * 86400000) AS INTEGER) <= CAST(ROUND((julianday(NEW.updated_at) - 2440587.5) * 86400000) AS INTEGER)
    AND (( NEW.status IN ('processing', 'released') AND NEW.response_json IS NULL
          AND NEW.error_json IS NULL AND NEW.completed_at IS NULL)
      OR (NEW.status = 'completed' AND NEW.response_json IS NOT NULL AND NEW.error_json IS NULL
          AND NEW.completed_at IS NOT NULL AND NEW.completed_at IS NEW.updated_at)
      OR (NEW.status = 'failed' AND NEW.response_json IS NULL AND NEW.error_json IS NOT NULL
          AND NEW.completed_at IS NOT NULL AND NEW.completed_at IS NEW.updated_at))
       AND NEW.status = 'processing' AND NEW.created_at IS NEW.updated_at
       AND CAST(ROUND((julianday(NEW.updated_at) - 2440587.5) * 86400000) AS INTEGER) <= CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)), 0)
        THEN RAISE(ABORT, 'invalid initial owner receipt') END;
    SELECT CASE
        WHEN EXISTS (SELECT 1 FROM owner_operation_receipts r
                     WHERE r.rowid = NEW.rowid AND r.id IS NOT NEW.id)
        THEN RAISE(ABORT, 'owner receipt rowid replacement is forbidden')
        WHEN EXISTS (SELECT 1 FROM owner_operation_receipts r
                     WHERE replace(replace(replace(replace(lower(CASE WHEN typeof(r.id) = 'blob' THEN hex(r.id) ELSE CAST(r.id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') = replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.id) = 'blob' THEN hex(NEW.id) ELSE CAST(NEW.id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '')
                       AND (r.id IS NOT NEW.id OR r.scope_key IS NOT NEW.scope_key
                         OR r.owner_slug IS NOT NEW.owner_slug OR r.idempotency_key IS NOT NEW.idempotency_key))
        THEN RAISE(ABORT, 'owner receipt UUID replacement is forbidden')
        WHEN EXISTS (SELECT 1 FROM owner_operation_receipts r
                     WHERE r.scope_key = NEW.scope_key AND r.owner_slug = NEW.owner_slug
                       AND r.idempotency_key = NEW.idempotency_key)
        THEN RAISE(IGNORE)
    END;
END;

CREATE TRIGGER outbox_owner_receipt_update_guard BEFORE UPDATE ON owner_operation_receipts
WHEN NOT COALESCE((
    NEW.rowid IS OLD.rowid AND NEW.id IS OLD.id
    AND NEW.tenant_id IS OLD.tenant_id
    AND NEW.scope_key IS OLD.scope_key
    AND NEW.owner_slug IS OLD.owner_slug
    AND NEW.idempotency_key IS OLD.idempotency_key
    AND NEW.operation IS OLD.operation
    AND NEW.request_hash IS OLD.request_hash
    AND NEW.created_at IS OLD.created_at
    AND length(replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.id) = 'blob' THEN hex(NEW.id) ELSE CAST(NEW.id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '')) = 32 AND replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.id) = 'blob' THEN hex(NEW.id) ELSE CAST(NEW.id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') NOT GLOB '*[^0-9a-f]*'
    AND replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.id) = 'blob' THEN hex(NEW.id) ELSE CAST(NEW.id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') <> '00000000000000000000000000000000'
    AND length(replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.lease_token) = 'blob' THEN hex(NEW.lease_token) ELSE CAST(NEW.lease_token AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '')) = 32 AND replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.lease_token) = 'blob' THEN hex(NEW.lease_token) ELSE CAST(NEW.lease_token AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') NOT GLOB '*[^0-9a-f]*'
    AND replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.lease_token) = 'blob' THEN hex(NEW.lease_token) ELSE CAST(NEW.lease_token AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') <> '00000000000000000000000000000000'
    AND ((NEW.tenant_id IS NULL AND NEW.scope_key = 'platform') OR
         (NEW.tenant_id IS NOT NULL AND length(replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.tenant_id) = 'blob' THEN hex(NEW.tenant_id) ELSE CAST(NEW.tenant_id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '')) = 32
          AND replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.tenant_id) = 'blob' THEN hex(NEW.tenant_id) ELSE CAST(NEW.tenant_id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') NOT GLOB '*[^0-9a-f]*'
          AND replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.tenant_id) = 'blob' THEN hex(NEW.tenant_id) ELSE CAST(NEW.tenant_id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') <> '00000000000000000000000000000000'
          AND length(NEW.scope_key) = 43 AND substr(NEW.scope_key, 1, 7) = 'tenant:'
          AND replace(substr(NEW.scope_key, 8), '-', '') = replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.tenant_id) = 'blob' THEN hex(NEW.tenant_id) ELSE CAST(NEW.tenant_id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '')
          AND substr(NEW.scope_key, 16, 1) = '-' AND substr(NEW.scope_key, 21, 1) = '-'
          AND substr(NEW.scope_key, 26, 1) = '-' AND substr(NEW.scope_key, 31, 1) = '-'))
    AND typeof(NEW.request_hash) = 'text' AND length(NEW.request_hash) = 64
    AND NEW.request_hash NOT GLOB '*[^0-9a-f]*'
    AND NEW.status IN ('processing', 'released', 'completed', 'failed')
    AND NEW.created_at IS NOT NULL AND NEW.updated_at IS NOT NULL
    AND julianday(NEW.created_at) IS NOT NULL AND julianday(NEW.updated_at) IS NOT NULL AND CAST(ROUND((julianday(NEW.created_at) - 2440587.5) * 86400000) AS INTEGER) <= CAST(ROUND((julianday(NEW.updated_at) - 2440587.5) * 86400000) AS INTEGER)
    AND (( NEW.status IN ('processing', 'released') AND NEW.response_json IS NULL
          AND NEW.error_json IS NULL AND NEW.completed_at IS NULL)
      OR (NEW.status = 'completed' AND NEW.response_json IS NOT NULL AND NEW.error_json IS NULL
          AND NEW.completed_at IS NOT NULL AND NEW.completed_at IS NEW.updated_at)
      OR (NEW.status = 'failed' AND NEW.response_json IS NULL AND NEW.error_json IS NOT NULL
          AND NEW.completed_at IS NOT NULL AND NEW.completed_at IS NEW.updated_at))
    AND CAST(ROUND((julianday(NEW.updated_at) - 2440587.5) * 86400000) AS INTEGER) <= CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)
    AND CAST(ROUND((julianday(NEW.updated_at) - 2440587.5) * 86400000) AS INTEGER) >= CAST(ROUND((julianday(OLD.updated_at) - 2440587.5) * 86400000) AS INTEGER)
    AND (
        (NEW.status IS OLD.status AND NEW.lease_token IS OLD.lease_token AND NEW.updated_at IS OLD.updated_at AND NEW.response_json IS OLD.response_json AND NEW.error_json IS OLD.error_json AND NEW.completed_at IS OLD.completed_at)
        OR (OLD.status = 'processing' AND CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER) >= CAST(ROUND((julianday(OLD.updated_at) - 2440587.5) * 86400000) AS INTEGER)
          AND CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER) < CAST(ROUND((julianday(OLD.updated_at) - 2440587.5) * 86400000) AS INTEGER) + 300000
          AND ((NEW.status IN ('processing', 'completed', 'failed') AND NEW.lease_token IS OLD.lease_token)
            OR (NEW.status = 'released' AND replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.lease_token) = 'blob' THEN hex(NEW.lease_token) ELSE CAST(NEW.lease_token AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') <> replace(replace(replace(replace(lower(CASE WHEN typeof(OLD.lease_token) = 'blob' THEN hex(OLD.lease_token) ELSE CAST(OLD.lease_token AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', ''))))
        OR (OLD.status = 'processing' AND NEW.status = 'processing'
          AND CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER) >= CAST(ROUND((julianday(OLD.updated_at) - 2440587.5) * 86400000) AS INTEGER) + 300000
          AND CAST(ROUND((julianday(NEW.updated_at) - 2440587.5) * 86400000) AS INTEGER) >= CAST(ROUND((julianday(OLD.updated_at) - 2440587.5) * 86400000) AS INTEGER) + 300000
          AND replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.lease_token) = 'blob' THEN hex(NEW.lease_token) ELSE CAST(NEW.lease_token AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') <> replace(replace(replace(replace(lower(CASE WHEN typeof(OLD.lease_token) = 'blob' THEN hex(OLD.lease_token) ELSE CAST(OLD.lease_token AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', ''))
        OR (OLD.status = 'released' AND NEW.status = 'processing'
          AND replace(replace(replace(replace(lower(CASE WHEN typeof(NEW.lease_token) = 'blob' THEN hex(NEW.lease_token) ELSE CAST(NEW.lease_token AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') <> replace(replace(replace(replace(lower(CASE WHEN typeof(OLD.lease_token) = 'blob' THEN hex(OLD.lease_token) ELSE CAST(OLD.lease_token AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', ''))
    )
), 0)
BEGIN SELECT RAISE(ABORT, 'invalid owner receipt identity or transition'); END;

CREATE TRIGGER outbox_owner_receipt_delete_guard BEFORE DELETE ON owner_operation_receipts
WHEN NOT EXISTS (
    SELECT 1 FROM outbox_owner_receipt_retention_policy p CROSS JOIN outbox_temporal_clock c
    WHERE p.id = 1 AND p.bound = 1 AND p.retention_ms IS NOT NULL AND c.id = 1
      AND OLD.status IN ('completed', 'failed') AND OLD.completed_at IS NOT NULL
      AND CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER) >= c.high_water_ms
      AND CAST(ROUND((julianday(OLD.completed_at) - 2440587.5) * 86400000) AS INTEGER) <= CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER) - p.retention_ms
)
BEGIN SELECT RAISE(ABORT, 'owner receipt retention age or policy is invalid'); END;

CREATE TRIGGER outbox_owner_receipt_policy_no_insert BEFORE INSERT ON outbox_owner_receipt_retention_policy
BEGIN SELECT RAISE(ABORT, 'owner receipt retention singleton cannot be inserted'); END;
CREATE TRIGGER outbox_owner_receipt_policy_no_delete BEFORE DELETE ON outbox_owner_receipt_retention_policy
BEGIN SELECT RAISE(ABORT, 'owner receipt retention singleton cannot be removed'); END;
CREATE TRIGGER outbox_owner_receipt_policy_update_guard BEFORE UPDATE ON outbox_owner_receipt_retention_policy
WHEN NEW.id IS NOT OLD.id OR NEW.rowid IS NOT OLD.rowid OR NEW.bound < OLD.bound
 OR typeof(NEW.bound) <> 'integer' OR (NEW.retention_ms IS NOT NULL AND typeof(NEW.retention_ms) <> 'integer')
BEGIN SELECT RAISE(ABORT, 'invalid owner receipt retention policy'); END;
"#;

/// Immutable receipt request/terminal state and a separate durable retention
/// singleton. Existing data is validated, never repaired or deleted.
pub async fn create_outbox_owner_receipt_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let nested = SchemaManager::new(&txn);
    let manager = &nested;
    let db = manager.get_connection();
    let backend = manager.get_database_backend();
    if !manager
        .has_table("outbox_owner_receipt_retention_policy")
        .await?
    {
        db.execute_unprepared(
            "CREATE TABLE outbox_owner_receipt_retention_policy (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            bound INTEGER NOT NULL CHECK (bound IN (0, 1)),
            retention_ms BIGINT CHECK (retention_ms BETWEEN 1 AND 315360000000),
            CHECK (bound = 1 OR retention_ms IS NULL)
        )",
        )
        .await?;
        db.execute_unprepared(
            "INSERT INTO outbox_owner_receipt_retention_policy (id, bound) VALUES (1, 0)",
        )
        .await?;
    }
    let validation = match backend {
        DbBackend::Postgres => {
            db.execute_unprepared("LOCK TABLE outbox_owner_receipt_retention_policy, owner_operation_receipts IN ACCESS EXCLUSIVE MODE NOWAIT").await?;
            r#"SELECT 1 FROM owner_operation_receipts r WHERE NOT COALESCE((r.id <> '00000000-0000-0000-0000-000000000000'::uuid
    AND r.lease_token <> '00000000-0000-0000-0000-000000000000'::uuid
    AND ((r.tenant_id IS NULL AND r.scope_key = 'platform') OR
         (r.tenant_id IS NOT NULL AND r.tenant_id <> '00000000-0000-0000-0000-000000000000'::uuid
          AND r.scope_key = 'tenant:' || r.tenant_id::text))
    AND r.request_hash ~ '^[0-9a-f]{64}$'
            AND r.status IN ('processing', 'released', 'completed', 'failed')
    AND r.created_at IS NOT NULL AND r.updated_at IS NOT NULL
    AND r.created_at <= r.updated_at
    AND (( r.status IN ('processing', 'released') AND r.response_json IS NULL
          AND r.error_json IS NULL AND r.completed_at IS NULL)
      OR (r.status = 'completed' AND r.response_json IS NOT NULL AND r.error_json IS NULL
          AND r.completed_at IS NOT NULL AND r.completed_at = r.updated_at)
      OR (r.status = 'failed' AND r.response_json IS NULL AND r.error_json IS NOT NULL
          AND r.completed_at IS NOT NULL AND r.completed_at = r.updated_at))), false) LIMIT 1"#
        }
        DbBackend::Sqlite => {
            db.execute_unprepared(
                "UPDATE outbox_owner_receipt_retention_policy SET bound = bound WHERE 1 = 0",
            )
            .await?;
            r#"SELECT 1 FROM owner_operation_receipts r WHERE NOT COALESCE((length(replace(replace(replace(replace(lower(CASE WHEN typeof(r.id) = 'blob' THEN hex(r.id) ELSE CAST(r.id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '')) = 32 AND replace(replace(replace(replace(lower(CASE WHEN typeof(r.id) = 'blob' THEN hex(r.id) ELSE CAST(r.id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') NOT GLOB '*[^0-9a-f]*'
    AND replace(replace(replace(replace(lower(CASE WHEN typeof(r.id) = 'blob' THEN hex(r.id) ELSE CAST(r.id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') <> '00000000000000000000000000000000'
    AND length(replace(replace(replace(replace(lower(CASE WHEN typeof(r.lease_token) = 'blob' THEN hex(r.lease_token) ELSE CAST(r.lease_token AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '')) = 32 AND replace(replace(replace(replace(lower(CASE WHEN typeof(r.lease_token) = 'blob' THEN hex(r.lease_token) ELSE CAST(r.lease_token AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') NOT GLOB '*[^0-9a-f]*'
    AND replace(replace(replace(replace(lower(CASE WHEN typeof(r.lease_token) = 'blob' THEN hex(r.lease_token) ELSE CAST(r.lease_token AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') <> '00000000000000000000000000000000'
    AND ((r.tenant_id IS NULL AND r.scope_key = 'platform') OR
         (r.tenant_id IS NOT NULL AND length(replace(replace(replace(replace(lower(CASE WHEN typeof(r.tenant_id) = 'blob' THEN hex(r.tenant_id) ELSE CAST(r.tenant_id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '')) = 32
          AND replace(replace(replace(replace(lower(CASE WHEN typeof(r.tenant_id) = 'blob' THEN hex(r.tenant_id) ELSE CAST(r.tenant_id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') NOT GLOB '*[^0-9a-f]*'
          AND replace(replace(replace(replace(lower(CASE WHEN typeof(r.tenant_id) = 'blob' THEN hex(r.tenant_id) ELSE CAST(r.tenant_id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '') <> '00000000000000000000000000000000'
          AND length(r.scope_key) = 43 AND substr(r.scope_key, 1, 7) = 'tenant:'
          AND replace(substr(r.scope_key, 8), '-', '') = replace(replace(replace(replace(lower(CASE WHEN typeof(r.tenant_id) = 'blob' THEN hex(r.tenant_id) ELSE CAST(r.tenant_id AS TEXT) END), 'urn:uuid:', ''), '{', ''), '}', ''), '-', '')
          AND substr(r.scope_key, 16, 1) = '-' AND substr(r.scope_key, 21, 1) = '-'
          AND substr(r.scope_key, 26, 1) = '-' AND substr(r.scope_key, 31, 1) = '-'))
    AND typeof(r.request_hash) = 'text' AND length(r.request_hash) = 64
    AND r.request_hash NOT GLOB '*[^0-9a-f]*'
            AND r.status IN ('processing', 'released', 'completed', 'failed')
    AND r.created_at IS NOT NULL AND r.updated_at IS NOT NULL
    AND julianday(r.created_at) IS NOT NULL AND julianday(r.updated_at) IS NOT NULL AND CAST(ROUND((julianday(r.created_at) - 2440587.5) * 86400000) AS INTEGER) <= CAST(ROUND((julianday(r.updated_at) - 2440587.5) * 86400000) AS INTEGER)
    AND (( r.status IN ('processing', 'released') AND r.response_json IS NULL
          AND r.error_json IS NULL AND r.completed_at IS NULL)
      OR (r.status = 'completed' AND r.response_json IS NOT NULL AND r.error_json IS NULL
          AND r.completed_at IS NOT NULL AND r.completed_at IS r.updated_at)
      OR (r.status = 'failed' AND r.response_json IS NULL AND r.error_json IS NOT NULL
          AND r.completed_at IS NOT NULL AND r.completed_at IS r.updated_at))), 0) LIMIT 1"#
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported owner receipt integrity backend".into(),
            ));
        }
    };
    if db
        .query_one_raw(Statement::from_string(backend, validation))
        .await?
        .is_some()
    {
        return Err(DbErr::Migration(
            "invalid owner receipt history; offline reconciliation required".into(),
        ));
    }
    let policy = db.query_one_raw(Statement::from_string(backend,
        "SELECT COUNT(*) AS total, COUNT(CASE WHEN id = 1 AND bound IN (0, 1) AND (retention_ms IS NULL OR (bound = 1 AND retention_ms BETWEEN 1 AND 315360000000)) THEN 1 END) AS valid FROM outbox_owner_receipt_retention_policy"
    )).await?.ok_or_else(|| DbErr::Migration("owner receipt retention policy validation unavailable".into()))?;
    if policy.try_get::<i64>("", "total")? != 1 || policy.try_get::<i64>("", "valid")? != 1 {
        return Err(DbErr::Migration(
            "invalid owner receipt retention singleton; offline reconciliation required".into(),
        ));
    }
    // Match the bounded terminal scan and deterministic cursor order.
    db.execute_unprepared("CREATE INDEX IF NOT EXISTS idx_owner_receipt_terminal_retention ON owner_operation_receipts (completed_at, id) WHERE status IN ('completed', 'failed') AND completed_at IS NOT NULL").await?;
    match backend {
        DbBackend::Postgres => {
            db.execute_unprepared(POSTGRES_OWNER_RECEIPT_GUARDS).await?;
            for sql in [
                "DROP TRIGGER IF EXISTS outbox_owner_receipt_guard ON owner_operation_receipts",
                "DROP TRIGGER IF EXISTS outbox_owner_receipt_no_truncate ON owner_operation_receipts",
                "DROP TRIGGER IF EXISTS outbox_owner_receipt_policy_guard ON outbox_owner_receipt_retention_policy",
                "DROP TRIGGER IF EXISTS outbox_owner_receipt_policy_no_truncate ON outbox_owner_receipt_retention_policy",
                "CREATE TRIGGER outbox_owner_receipt_guard BEFORE INSERT OR UPDATE OR DELETE ON owner_operation_receipts FOR EACH ROW EXECUTE FUNCTION outbox_guard_owner_receipt()",
                "CREATE TRIGGER outbox_owner_receipt_no_truncate BEFORE TRUNCATE ON owner_operation_receipts FOR EACH STATEMENT EXECUTE FUNCTION outbox_guard_owner_receipt()",
                "CREATE TRIGGER outbox_owner_receipt_policy_guard BEFORE INSERT OR UPDATE OR DELETE ON outbox_owner_receipt_retention_policy FOR EACH ROW EXECUTE FUNCTION outbox_guard_owner_receipt_retention_policy()",
                "CREATE TRIGGER outbox_owner_receipt_policy_no_truncate BEFORE TRUNCATE ON outbox_owner_receipt_retention_policy FOR EACH STATEMENT EXECUTE FUNCTION outbox_guard_owner_receipt_retention_policy()",
            ] {
                db.execute_unprepared(sql).await?;
            }
        }
        DbBackend::Sqlite => {
            for name in [
                "outbox_owner_receipt_insert_guard",
                "outbox_owner_receipt_update_guard",
                "outbox_owner_receipt_delete_guard",
                "outbox_owner_receipt_policy_no_insert",
                "outbox_owner_receipt_policy_no_delete",
                "outbox_owner_receipt_policy_update_guard",
            ] {
                db.execute_unprepared(&format!("DROP TRIGGER IF EXISTS {name}"))
                    .await?;
            }
            db.execute_unprepared(SQLITE_OWNER_RECEIPT_GUARDS).await?;
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported owner receipt integrity backend".into(),
            ));
        }
    }
    txn.commit().await
}

async fn drop_outbox_owner_receipt_integrity(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    if !manager
        .has_table("outbox_owner_receipt_retention_policy")
        .await?
    {
        return Ok(());
    }
    let db = manager.get_connection();
    if manager.get_database_backend() == DbBackend::Postgres {
        db.execute_unprepared(
            "DROP TRIGGER IF EXISTS outbox_owner_receipt_guard ON owner_operation_receipts",
        )
        .await?;
        db.execute_unprepared(
            "DROP TRIGGER IF EXISTS outbox_owner_receipt_no_truncate ON owner_operation_receipts",
        )
        .await?;
        db.execute_unprepared("DROP TABLE outbox_owner_receipt_retention_policy")
            .await?;
        db.execute_unprepared("DROP FUNCTION IF EXISTS outbox_guard_owner_receipt()")
            .await?;
        db.execute_unprepared(
            "DROP FUNCTION IF EXISTS outbox_guard_owner_receipt_retention_policy()",
        )
        .await?;
    } else {
        db.execute_unprepared("DROP TRIGGER IF EXISTS outbox_owner_receipt_delete_guard")
            .await?;
        db.execute_unprepared("DROP TABLE outbox_owner_receipt_retention_policy")
            .await?;
    }
    Ok(())
}

/// Schema-local cooperative relay waiters; not durable event permits.
/// The policy row serializes all canonical queue mutations.
pub async fn create_outbox_admission_waiters(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    match manager.get_database_backend() {
        DbBackend::Postgres | DbBackend::Sqlite => {}
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox admission backend".into(),
            ));
        }
    }
    manager
        .get_connection()
        .execute_unprepared(
            "CREATE TABLE IF NOT EXISTS outbox_admission_waiters (
            ticket BIGINT NOT NULL PRIMARY KEY CHECK (ticket > 0),
            incarnation VARCHAR(36) NOT NULL UNIQUE CHECK (length(incarnation) = 36),
            expires_at_ms BIGINT NOT NULL CHECK (expires_at_ms >= 0)
        )",
        )
        .await?;
    Ok(())
}

pub async fn drop_outbox_admission_waiters(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    manager
        .get_connection()
        .execute_unprepared("DROP TABLE IF EXISTS outbox_admission_waiters")
        .await?;
    Ok(())
}

// A raw writer already owns an implicit queue relation lock. It must not
// wait for the earlier execution-policy authority. Reserve both before
// any row-level mutation; READ COMMITTED is required for fresh queue reads.
const POSTGRES_ADMISSION_WAITER_FENCE: &str = r#"
CREATE OR REPLACE FUNCTION outbox_fence_admission_waiters() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE
    bound_ttl bigint;
BEGIN
    IF TG_OP = 'TRUNCATE' THEN
        RAISE EXCEPTION 'outbox admission queue cannot be truncated' USING ERRCODE = '23514';
    END IF;
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'outbox admission queue requires READ COMMITTED' USING ERRCODE = '23514';
    END IF;
    EXECUTE format('LOCK TABLE %I.outbox_execution_policy IN ROW SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format('SELECT claim_ttl_ms FROM %I.outbox_execution_policy WHERE id = 1 FOR UPDATE NOWAIT', TG_TABLE_SCHEMA)
        INTO bound_ttl;
    IF bound_ttl IS NULL THEN
        RAISE EXCEPTION 'outbox execution policy is missing or unbound' USING ERRCODE = '23514';
    END IF;
    EXECUTE format('LOCK TABLE %I.outbox_admission_waiters IN SHARE ROW EXCLUSIVE MODE NOWAIT', TG_TABLE_SCHEMA);
    RETURN NULL;
END $body$;
"#;

const POSTGRES_ADMISSION_WAITER_GUARD: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_admission_waiter() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE
    now_ms bigint;
    queue_size bigint;
    tail bigint;
BEGIN
    now_ms := floor(extract(epoch from clock_timestamp()) * 1000)::bigint;
    IF NEW.ticket IS NULL OR NEW.ticket <= 0
       OR NEW.incarnation IS NULL
       OR NEW.incarnation !~ '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'
       OR NEW.incarnation = '00000000-0000-0000-0000-000000000000'
       OR NEW.expires_at_ms IS NULL OR NEW.expires_at_ms < 0
       OR NEW.expires_at_ms > now_ms + 5000 THEN
        RAISE EXCEPTION 'invalid outbox admission ticket' USING ERRCODE = '23514';
    END IF;
    IF TG_OP = 'UPDATE' THEN
        IF NEW.ticket IS DISTINCT FROM OLD.ticket OR NEW.incarnation IS DISTINCT FROM OLD.incarnation
           OR NEW.expires_at_ms < OLD.expires_at_ms THEN
            RAISE EXCEPTION 'outbox admission ticket identity/order is immutable' USING ERRCODE = '23514';
        END IF;
    ELSE
        EXECUTE format('SELECT count(*), coalesce(max(ticket), 0) FROM %I.outbox_admission_waiters', TG_TABLE_SCHEMA)
            INTO queue_size, tail;
        IF queue_size >= 1024 OR tail = 9223372036854775807 OR NEW.ticket - 1 <> tail THEN
            RAISE EXCEPTION 'outbox admission queue is full or ticket is out of order' USING ERRCODE = '23514';
        END IF;
        IF NEW.expires_at_ms <= now_ms THEN
            RAISE EXCEPTION 'new outbox admission ticket is already expired' USING ERRCODE = '23514';
        END IF;
    END IF;
    RETURN NEW;
END $body$;
"#;

// SQLite REPLACE can delete conflicting rows without executing a DELETE
// trigger. Reject every conflicting key, including an explicit rowid,
// before insertion. UPDATE OR REPLACE cannot change any identity key.
const SQLITE_ADMISSION_WAITER_GUARDS: &str = r#"
CREATE TRIGGER outbox_admission_waiter_insert_guard BEFORE INSERT ON outbox_admission_waiters
BEGIN
    SELECT CASE WHEN NOT EXISTS (SELECT 1 FROM outbox_execution_policy WHERE id = 1 AND claim_ttl_ms IS NOT NULL)
        THEN RAISE(ABORT, 'outbox execution policy is missing or unbound') END;
    SELECT CASE WHEN typeof(NEW.ticket) <> 'integer' OR NEW.ticket <= 0
        OR typeof(NEW.incarnation) <> 'text' OR length(NEW.incarnation) <> 36
        OR length(CAST(NEW.incarnation AS BLOB)) <> 36
        OR substr(NEW.incarnation, 9, 1) <> '-' OR substr(NEW.incarnation, 14, 1) <> '-'
        OR substr(NEW.incarnation, 19, 1) <> '-' OR substr(NEW.incarnation, 24, 1) <> '-'
        OR length(replace(NEW.incarnation, '-', '')) <> 32
        OR replace(NEW.incarnation, '-', '') GLOB '*[^0-9a-f]*'
        OR NEW.incarnation = '00000000-0000-0000-0000-000000000000'
        OR typeof(NEW.expires_at_ms) <> 'integer'
        OR NEW.expires_at_ms <= CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)
        OR NEW.expires_at_ms > CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER) + 5000
        THEN RAISE(ABORT, 'invalid outbox admission ticket') END;
    SELECT CASE WHEN EXISTS (SELECT 1 FROM outbox_admission_waiters
        WHERE ticket = NEW.ticket OR incarnation = NEW.incarnation OR rowid = NEW.rowid)
        OR (SELECT COUNT(*) FROM outbox_admission_waiters) >= 1024
        OR NEW.ticket - 1 <> (SELECT COALESCE(MAX(ticket), 0) FROM outbox_admission_waiters)
        THEN RAISE(ABORT, 'outbox admission queue is full or ticket is out of order') END;
END;

CREATE TRIGGER outbox_admission_waiter_update_guard BEFORE UPDATE ON outbox_admission_waiters
BEGIN
    SELECT CASE WHEN NOT EXISTS (SELECT 1 FROM outbox_execution_policy WHERE id = 1 AND claim_ttl_ms IS NOT NULL)
        THEN RAISE(ABORT, 'outbox execution policy is missing or unbound') END;
    SELECT CASE WHEN NEW.ticket IS NOT OLD.ticket OR NEW.incarnation IS NOT OLD.incarnation
        OR NEW.rowid IS NOT OLD.rowid OR typeof(NEW.expires_at_ms) <> 'integer'
        OR NEW.expires_at_ms < OLD.expires_at_ms
        OR NEW.expires_at_ms > CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER) + 5000
        THEN RAISE(ABORT, 'invalid outbox admission ticket renewal') END;
END;

CREATE TRIGGER outbox_admission_waiter_delete_guard BEFORE DELETE ON outbox_admission_waiters
WHEN NOT EXISTS (SELECT 1 FROM outbox_execution_policy WHERE id = 1 AND claim_ttl_ms IS NOT NULL)
BEGIN SELECT RAISE(ABORT, 'outbox execution policy is missing or unbound'); END;
"#;

/// Install only after stopping/draining old workers. Refuse malformed
/// preexisting tickets rather than silently resetting the queue.
pub async fn create_outbox_admission_waiter_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let nested = SchemaManager::new(&txn);
    let backend = txn.get_database_backend();
    let invalid = match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared("LOCK TABLE outbox_execution_policy IN ROW SHARE MODE NOWAIT")
                .await?;
            txn.query_one_raw(Statement::from_string(
                backend,
                "SELECT id FROM outbox_execution_policy WHERE id = 1 FOR UPDATE NOWAIT",
            ))
            .await?
            .ok_or_else(|| DbErr::Migration("outbox execution policy missing".into()))?;
            txn.execute_unprepared(
                "LOCK TABLE outbox_admission_waiters IN ACCESS EXCLUSIVE MODE NOWAIT",
            )
            .await?;
            "ticket <= 0 OR incarnation !~ '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$' OR incarnation = '00000000-0000-0000-0000-000000000000' OR expires_at_ms < 0 OR expires_at_ms > floor(extract(epoch from clock_timestamp()) * 1000)::bigint + 5000"
        }
        DbBackend::Sqlite => {
            txn.execute_unprepared(
                "UPDATE outbox_execution_policy SET max_in_flight = max_in_flight WHERE 1 = 0",
            )
            .await?;
            "typeof(ticket) <> 'integer' OR ticket <= 0 OR typeof(incarnation) <> 'text' OR length(incarnation) <> 36 OR length(CAST(incarnation AS BLOB)) <> 36 OR substr(incarnation,9,1) <> '-' OR substr(incarnation,14,1) <> '-' OR substr(incarnation,19,1) <> '-' OR substr(incarnation,24,1) <> '-' OR length(replace(incarnation,'-','')) <> 32 OR replace(incarnation,'-','') GLOB '*[^0-9a-f]*' OR incarnation = '00000000-0000-0000-0000-000000000000' OR typeof(expires_at_ms) <> 'integer' OR expires_at_ms < 0 OR expires_at_ms > CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER) + 5000"
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox admission backend".into(),
            ));
        }
    };
    let row = txn.query_one_raw(Statement::from_string(backend, format!(
        "SELECT COUNT(*) AS total, COALESCE(SUM(CASE WHEN {invalid} THEN 1 ELSE 0 END), 0) AS invalid FROM outbox_admission_waiters"
    ))).await?.ok_or_else(|| DbErr::Migration("outbox admission queue validation missing".into()))?;
    if row.try_get::<i64>("", "total")? > 1024 || row.try_get::<i64>("", "invalid")? != 0 {
        return Err(DbErr::Migration(
            "invalid existing outbox admission queue; offline recovery required".into(),
        ));
    }
    drop_outbox_admission_waiter_integrity(&nested).await?;
    match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared(POSTGRES_ADMISSION_WAITER_FENCE)
                .await?;
            txn.execute_unprepared(POSTGRES_ADMISSION_WAITER_GUARD)
                .await?;
            for sql in [
                "CREATE TRIGGER outbox_admission_waiter_fence BEFORE INSERT OR UPDATE OR DELETE OR TRUNCATE ON outbox_admission_waiters FOR EACH STATEMENT EXECUTE FUNCTION outbox_fence_admission_waiters()",
                "CREATE TRIGGER outbox_admission_waiter_guard BEFORE INSERT OR UPDATE ON outbox_admission_waiters FOR EACH ROW EXECUTE FUNCTION outbox_guard_admission_waiter()",
            ] {
                txn.execute_unprepared(sql).await?;
            }
        }
        DbBackend::Sqlite => {
            txn.execute_unprepared(SQLITE_ADMISSION_WAITER_GUARDS)
                .await?;
        }
        _ => unreachable!(),
    }
    txn.commit().await
}

pub async fn drop_outbox_admission_waiter_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    let db = manager.get_connection();
    let statements: &[&str] = match manager.get_database_backend() {
        DbBackend::Postgres => &[
            "DROP TRIGGER IF EXISTS outbox_admission_waiter_fence ON outbox_admission_waiters",
            "DROP TRIGGER IF EXISTS outbox_admission_waiter_guard ON outbox_admission_waiters",
            "DROP FUNCTION IF EXISTS outbox_fence_admission_waiters()",
            "DROP FUNCTION IF EXISTS outbox_guard_admission_waiter()",
        ],
        DbBackend::Sqlite => &[
            "DROP TRIGGER IF EXISTS outbox_admission_waiter_insert_guard",
            "DROP TRIGGER IF EXISTS outbox_admission_waiter_update_guard",
            "DROP TRIGGER IF EXISTS outbox_admission_waiter_delete_guard",
        ],
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox admission backend".into(),
            ));
        }
    };
    for sql in statements {
        db.execute_unprepared(sql).await?;
    }
    Ok(())
}

// A live exact dispatch intent is not a renewable pre-publication claim.
// Older interrupted evidence must not prevent a successor's refresh.
const POSTGRES_LIVE_CLAIM_GUARD: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_live_claim() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE
    ttl_ms bigint;
    floor_ms bigint;
    now_at timestamptz;
    exact_open boolean;
BEGIN
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'outbox claim admission requires READ COMMITTED' USING ERRCODE = '23514';
    END IF;
    -- Direct DML already owns the event row; never wait for the earlier
    -- policy row. Reserve late read relations before other state guards.
    EXECUTE format('LOCK TABLE %I.outbox_execution_policy IN ROW EXCLUSIVE MODE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format('SELECT claim_ttl_ms FROM %I.outbox_execution_policy WHERE id = 1 FOR UPDATE NOWAIT', TG_TABLE_SCHEMA) INTO ttl_ms;
    EXECUTE format('LOCK TABLE %I.outbox_dispatch_attempts, %I.outbox_temporal_clock IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA, TG_TABLE_SCHEMA);
    EXECUTE format('SELECT high_water_ms FROM %I.outbox_temporal_clock WHERE id = 1', TG_TABLE_SCHEMA) INTO floor_ms;
    now_at := clock_timestamp();
    IF ttl_ms IS NULL OR floor_ms IS NULL
       OR floor(extract(epoch FROM now_at) * 1000) < floor_ms
       OR NOT isfinite(NEW.claimed_at) OR NEW.claimed_at > now_at THEN
        RAISE EXCEPTION 'outbox claim timestamp exceeds temporal authority' USING ERRCODE = '23514';
    END IF;
    IF OLD.claimed_by IS NOT NULL AND OLD.claimed_at IS NOT NULL THEN
        IF NOT isfinite(OLD.claimed_at) THEN
            RAISE EXCEPTION 'invalid existing outbox claim timestamp' USING ERRCODE = '23514';
        END IF;
        IF OLD.claimed_at > now_at - ttl_ms * interval '1 millisecond' THEN
            EXECUTE format('SELECT EXISTS (SELECT 1 FROM %I.outbox_dispatch_attempts WHERE event_id = $1 AND state = ''open'' AND claim_token = $2)', TG_TABLE_SCHEMA)
                INTO exact_open USING OLD.id, OLD.claimed_by;
            IF exact_open THEN
                RAISE EXCEPTION 'outbox live dispatch intent cannot rotate its claim' USING ERRCODE = '23514';
            END IF;
        END IF;
    END IF;
    RETURN NEW;
END $body$;
"#;

const SQLITE_LIVE_CLAIM_GUARD: &str = r#"
CREATE TRIGGER outbox_live_claim_guard BEFORE UPDATE ON sys_events
WHEN NEW.claimed_by IS NOT NULL AND NEW.claimed_at IS NOT NULL
 AND (NEW.claimed_by IS NOT OLD.claimed_by OR NEW.claimed_at IS NOT OLD.claimed_at)
BEGIN
    SELECT CASE WHEN NOT EXISTS (
        SELECT 1 FROM outbox_execution_policy p CROSS JOIN outbox_temporal_clock c
        WHERE p.id = 1 AND p.claim_ttl_ms IS NOT NULL AND c.id = 1
          AND c.high_water_ms <= CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)
          AND typeof(NEW.claimed_at) = 'text' AND julianday(NEW.claimed_at) IS NOT NULL
          AND julianday(NEW.claimed_at) <= julianday('now')
    ) THEN RAISE(ABORT, 'outbox claim timestamp exceeds temporal authority') END;
    SELECT CASE WHEN OLD.claimed_by IS NOT NULL AND OLD.claimed_at IS NOT NULL
        AND (julianday(OLD.claimed_at) IS NULL OR EXISTS (
            SELECT 1 FROM outbox_dispatch_attempts a CROSS JOIN outbox_execution_policy p
            WHERE a.event_id = OLD.id AND a.state = 'open' AND a.claim_token = OLD.claimed_by
              AND p.id = 1
              AND CAST(ROUND((julianday(OLD.claimed_at) - 2440587.5) * 86400000) AS INTEGER)
                  > CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER) - p.claim_ttl_ms
        )) THEN RAISE(ABORT, 'outbox live dispatch intent cannot rotate its claim') END;
END;
"#;

/// Additive guard, installed after draining old relays. No historical
/// attempts or claims are rewritten and no broker outcome is inferred.
async fn set_outbox_live_claim_integrity(
    manager: &SchemaManager<'_>,
    install: bool,
) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    match txn.get_database_backend() {
        DbBackend::Postgres => {
            txn.execute_unprepared("LOCK TABLE outbox_execution_policy IN ROW SHARE MODE NOWAIT")
                .await?;
            txn.query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT id FROM outbox_execution_policy WHERE id = 1 FOR UPDATE NOWAIT",
            ))
            .await?
            .ok_or_else(|| DbErr::Migration("outbox execution policy missing".into()))?;
            txn.execute_unprepared("LOCK TABLE sys_events IN ACCESS EXCLUSIVE MODE NOWAIT")
                .await?;
            txn.execute_unprepared("LOCK TABLE outbox_dispatch_attempts, outbox_temporal_clock IN ACCESS SHARE MODE NOWAIT").await?;
            txn.execute_unprepared(
                "DROP TRIGGER IF EXISTS outbox_00_live_claim_guard ON sys_events",
            )
            .await?;
            if install {
                txn.execute_unprepared(POSTGRES_LIVE_CLAIM_GUARD).await?;
                txn.execute_unprepared("CREATE TRIGGER outbox_00_live_claim_guard BEFORE UPDATE ON sys_events FOR EACH ROW WHEN (NEW.claimed_by IS NOT NULL AND NEW.claimed_at IS NOT NULL AND (NEW.claimed_by IS DISTINCT FROM OLD.claimed_by OR NEW.claimed_at IS DISTINCT FROM OLD.claimed_at)) EXECUTE FUNCTION outbox_guard_live_claim()").await?;
            } else {
                txn.execute_unprepared("DROP FUNCTION IF EXISTS outbox_guard_live_claim()")
                    .await?;
            }
        }
        DbBackend::Sqlite => {
            txn.execute_unprepared(
                "UPDATE outbox_execution_policy SET max_in_flight = max_in_flight WHERE 1 = 0",
            )
            .await?;
            txn.execute_unprepared("DROP TRIGGER IF EXISTS outbox_live_claim_guard")
                .await?;
            if install {
                txn.execute_unprepared(SQLITE_LIVE_CLAIM_GUARD).await?;
            }
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox live claim backend".into(),
            ));
        }
    }
    txn.commit().await
}

pub async fn create_outbox_live_claim_integrity(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    set_outbox_live_claim_integrity(manager, true).await
}

pub async fn drop_outbox_live_claim_integrity(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    set_outbox_live_claim_integrity(manager, false).await
}

// Additive guards: the existing receipt identity and immutability rules remain
// installed. Historical corruption requires offline reconciliation, not a
// manufactured acknowledgement timestamp.
const POSTGRES_ACK_TIME_GUARD: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_ack_time() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE
    valid_ack boolean;
    invalid_ack boolean;
    now_at timestamptz;
BEGIN
    IF TG_TABLE_NAME = 'sys_event_consumer_receipts' THEN
        -- The earlier relation fence reserves registry and source modes.
        EXECUTE format('SELECT true FROM %I.sys_events WHERE id = $1 AND event_type = $2 AND created_at <= $3 FOR UPDATE NOWAIT', TG_TABLE_SCHEMA)
            INTO valid_ack USING NEW.outbox_event_id, NEW.event_type, NEW.acknowledged_at;
        now_at := clock_timestamp();
        IF valid_ack IS DISTINCT FROM true OR NEW.acknowledged_at IS NULL OR NEW.acknowledged_at > now_at THEN
            RAISE EXCEPTION 'invalid outbox acknowledgement time' USING ERRCODE = '23514';
        END IF;
        RETURN NEW;
    END IF;
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'outbox acknowledgement removal requires READ COMMITTED' USING ERRCODE = '23514';
    END IF;
    now_at := clock_timestamp();
    IF TG_TABLE_NAME = 'sys_events' THEN
        EXECUTE format('SELECT EXISTS (
            SELECT 1 FROM %1$I.sys_event_consumers c WHERE c.event_type = $2
            /* ROUTE_ACK_EVENT */
            AND NOT EXISTS (SELECT 1 FROM %1$I.sys_event_consumer_receipts r
                WHERE r.outbox_event_id = $1 AND r.consumer_key = c.consumer_key
                AND r.event_type = c.event_type AND r.acknowledged_at BETWEEN $3 AND $4)
        )', TG_TABLE_SCHEMA)
            INTO invalid_ack USING OLD.id, OLD.event_type, OLD.created_at, now_at;
    ELSIF TG_TABLE_NAME = 'sys_event_consumers' THEN
        /* LOCK_ACK_ROUTE */
        EXECUTE format('SELECT EXISTS (
            SELECT 1 FROM %1$I.sys_events e WHERE e.event_type = $1
            /* ROUTE_ACK_RETIRE */
            AND NOT EXISTS (SELECT 1 FROM %1$I.sys_event_consumer_receipts r
                WHERE r.outbox_event_id = e.id AND r.consumer_key = $2
                AND r.event_type = e.event_type AND r.acknowledged_at BETWEEN e.created_at AND $3)
        )', TG_TABLE_SCHEMA)
            INTO invalid_ack USING OLD.event_type, OLD.consumer_key, now_at /* ACK_ROUTE_ARG */;
    ELSE
        RAISE EXCEPTION 'unsupported outbox acknowledgement guard' USING ERRCODE = '23514';
    END IF;
    IF invalid_ack IS DISTINCT FROM false THEN
        RAISE EXCEPTION 'outbox requires temporally valid consumer acknowledgements' USING ERRCODE = '23514';
    END IF;
    RETURN OLD;
END $body$;
"#;

const SQLITE_ACK_TIME_GUARDS: &str = r#"
CREATE TRIGGER outbox_ack_time_insert BEFORE INSERT ON sys_event_consumer_receipts
WHEN NOT EXISTS (
    SELECT 1 FROM sys_event_consumer_receipts r
    WHERE r.outbox_event_id = NEW.outbox_event_id AND r.consumer_key = NEW.consumer_key
      AND r.event_type = NEW.event_type
)
AND NOT EXISTS (
    SELECT 1 FROM sys_events e WHERE e.id = NEW.outbox_event_id AND e.event_type = NEW.event_type
      AND julianday(NEW.acknowledged_at) BETWEEN julianday(e.created_at) AND julianday('now')
)
BEGIN SELECT RAISE(ABORT, 'invalid outbox acknowledgement time'); END;

CREATE TRIGGER outbox_ack_time_event_delete BEFORE DELETE ON sys_events
WHEN EXISTS (
    SELECT 1 FROM sys_event_consumers c WHERE c.event_type = OLD.event_type
      /* ROUTE_EVENT */
      AND NOT EXISTS (
        SELECT 1 FROM sys_event_consumer_receipts r
        WHERE r.outbox_event_id = OLD.id AND r.consumer_key = c.consumer_key
          AND r.event_type = c.event_type
          AND julianday(r.acknowledged_at) BETWEEN julianday(OLD.created_at) AND julianday('now')
      )
)
BEGIN SELECT RAISE(ABORT, 'outbox requires temporally valid consumer acknowledgements'); END;

CREATE TRIGGER outbox_ack_time_registry_delete BEFORE DELETE ON sys_event_consumers
WHEN EXISTS (
    SELECT 1 FROM sys_events e WHERE e.event_type = OLD.event_type
      /* ROUTE_RETIRE */
      AND NOT EXISTS (
        SELECT 1 FROM sys_event_consumer_receipts r
        WHERE r.outbox_event_id = e.id AND r.consumer_key = OLD.consumer_key
          AND r.event_type = e.event_type
          AND julianday(r.acknowledged_at) BETWEEN julianday(e.created_at) AND julianday('now')
      )
)
BEGIN SELECT RAISE(ABORT, 'outbox requires temporally valid consumer acknowledgements'); END;
"#;

const ACK_TIME_TRIGGERS: &[(&str, &str, &str)] = &[
    (
        "sys_event_consumer_receipts",
        "outbox_ack_time_insert",
        "INSERT",
    ),
    ("sys_events", "outbox_ack_time_event_delete", "DELETE"),
    (
        "sys_event_consumers",
        "outbox_ack_time_registry_delete",
        "DELETE",
    ),
];

async fn set_outbox_ack_time_integrity(
    manager: &SchemaManager<'_>,
    install: bool,
) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let backend = txn.get_database_backend();
    let invalid_sql = match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared(
                "LOCK TABLE sys_event_consumers, sys_events, sys_event_consumer_receipts IN ACCESS EXCLUSIVE MODE NOWAIT",
            ).await?;
            "SELECT COUNT(*) AS invalid FROM sys_event_consumer_receipts r
             LEFT JOIN sys_events e ON e.id = r.outbox_event_id
             WHERE e.id IS NULL OR e.event_type <> r.event_type
                OR (r.acknowledged_at BETWEEN e.created_at AND clock_timestamp()) IS NOT TRUE"
        }
        DbBackend::Sqlite => {
            txn.execute_unprepared(
                "UPDATE sys_event_consumers SET consumer_key = consumer_key WHERE 1 = 0",
            )
            .await?;
            "SELECT COUNT(*) AS invalid FROM sys_event_consumer_receipts r
             LEFT JOIN sys_events e ON e.id = r.outbox_event_id
             WHERE e.id IS NULL OR e.event_type <> r.event_type
                OR COALESCE(julianday(r.acknowledged_at) BETWEEN julianday(e.created_at) AND julianday('now'), 0) = 0"
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox ACK time backend".into(),
            ));
        }
    };
    if install {
        let row = txn
            .query_one_raw(Statement::from_string(backend, invalid_sql))
            .await?
            .ok_or_else(|| DbErr::Migration("outbox ACK time validation unavailable".into()))?;
        if row.try_get::<i64>("", "invalid")? != 0 {
            return Err(DbErr::Migration(
                "invalid historical outbox acknowledgement timestamps; offline reconciliation required".into(),
            ));
        }
    }
    for (table, name, _) in ACK_TIME_TRIGGERS {
        let sql = if backend == DbBackend::Postgres {
            format!("DROP TRIGGER IF EXISTS {name} ON {table}")
        } else {
            format!("DROP TRIGGER IF EXISTS {name}")
        };
        txn.execute_unprepared(&sql).await?;
    }
    let scoped = SchemaManager::new(&txn)
        .has_column("sys_event_consumers", "route_key")
        .await?;
    match backend {
        DbBackend::Postgres if install => {
            txn.execute_unprepared(&render_consumer_route_guards(
                POSTGRES_ACK_TIME_GUARD,
                scoped,
            ))
            .await?;
            for (table, name, operation) in ACK_TIME_TRIGGERS {
                txn.execute_unprepared(&format!(
                    "CREATE TRIGGER {name} BEFORE {operation} ON {table} FOR EACH ROW EXECUTE FUNCTION outbox_guard_ack_time()"
                )).await?;
            }
        }
        DbBackend::Postgres => {
            txn.execute_unprepared("DROP FUNCTION IF EXISTS outbox_guard_ack_time()")
                .await?;
        }
        DbBackend::Sqlite if install => {
            txn.execute_unprepared(&render_consumer_route_guards(
                SQLITE_ACK_TIME_GUARDS,
                scoped,
            ))
            .await?;
        }
        _ => {}
    }
    txn.commit().await
}

pub async fn create_outbox_ack_time_integrity(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    set_outbox_ack_time_integrity(manager, true).await
}

pub async fn drop_outbox_ack_time_integrity(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    set_outbox_ack_time_integrity(manager, false).await
}

// The identity guard runs first in PostgreSQL and pins both parent rows.
// SQLite serializes writers; the additional guard only reads parent history.
const POSTGRES_REPLAY_AUDIT_TIME_GUARD: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_replay_audit_time() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE
    valid_time boolean;
BEGIN
    EXECUTE format('LOCK TABLE %I.owner_operation_receipts, %I.sys_events, %I.outbox_temporal_clock IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA, TG_TABLE_SCHEMA, TG_TABLE_SCHEMA);
    EXECUTE format('SELECT EXISTS (
        SELECT 1 FROM %I.owner_operation_receipts r, %I.sys_events e, %I.outbox_temporal_clock c
        WHERE r.id = $1::uuid AND e.id = $2::uuid AND c.id = 1
          AND isfinite(r.created_at) AND isfinite(e.created_at)
          AND $3 >= floor(extract(epoch from r.created_at) * 1000)
          AND $3 >= floor(extract(epoch from e.created_at) * 1000)
          AND $3 <= floor(extract(epoch from clock_timestamp()) * 1000)
          AND c.high_water_ms <= floor(extract(epoch from clock_timestamp()) * 1000)
    )', TG_TABLE_SCHEMA, TG_TABLE_SCHEMA, TG_TABLE_SCHEMA)
        INTO valid_time USING NEW.operation_id, NEW.event_id, NEW.recorded_at_ms;
    IF valid_time IS DISTINCT FROM true THEN
        RAISE EXCEPTION 'invalid outbox replay audit time' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $body$;
CREATE TRIGGER outbox_dlq_replay_audit_time_guard BEFORE INSERT ON outbox_dlq_replay_audit
FOR EACH ROW EXECUTE FUNCTION outbox_guard_replay_audit_time();
"#;

const SQLITE_REPLAY_AUDIT_TIME_GUARD: &str = r#"
CREATE TRIGGER outbox_dlq_replay_audit_time_guard BEFORE INSERT ON outbox_dlq_replay_audit
WHEN NOT EXISTS (
    SELECT 1 FROM owner_operation_receipts r, sys_events e, outbox_temporal_clock c
    WHERE replace(lower(CASE WHEN typeof(r.id) = 'blob' THEN hex(r.id) ELSE CAST(r.id AS TEXT) END), '-', '') = replace(NEW.operation_id, '-', '')
      AND replace(lower(CASE WHEN typeof(e.id) = 'blob' THEN hex(e.id) ELSE CAST(e.id AS TEXT) END), '-', '') = replace(NEW.event_id, '-', '')
      AND c.id = 1
      AND NEW.recorded_at_ms >= CAST(ROUND((julianday(r.created_at) - 2440587.5) * 86400000) AS INTEGER)
      AND NEW.recorded_at_ms >= CAST(ROUND((julianday(e.created_at) - 2440587.5) * 86400000) AS INTEGER)
      AND NEW.recorded_at_ms <= CAST(ROUND((julianday('now') - 2440587.5) * 86400000) AS INTEGER)
      AND c.high_water_ms <= CAST(ROUND((julianday('now') - 2440587.5) * 86400000) AS INTEGER)
)
BEGIN SELECT RAISE(ABORT, 'invalid outbox replay audit time'); END;
"#;

async fn set_outbox_replay_audit_time_integrity(
    manager: &SchemaManager<'_>,
    install: bool,
) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let backend = txn.get_database_backend();
    let (drop_trigger, invalid_sql) = match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared("LOCK TABLE owner_operation_receipts, sys_events, outbox_dlq_replay_audit IN ACCESS EXCLUSIVE MODE NOWAIT").await?;
            txn.execute_unprepared("LOCK TABLE outbox_temporal_clock IN ACCESS SHARE MODE NOWAIT")
                .await?;
            (
                "DROP TRIGGER IF EXISTS outbox_dlq_replay_audit_time_guard ON outbox_dlq_replay_audit",
                "SELECT COUNT(*) AS invalid FROM outbox_dlq_replay_audit a
                 LEFT JOIN owner_operation_receipts r ON r.id::text = a.operation_id
                 LEFT JOIN sys_events e ON e.id::text = a.event_id
                 WHERE a.recorded_at_ms > floor(extract(epoch from clock_timestamp()) * 1000)
                   OR (r.id IS NOT NULL AND (NOT isfinite(r.created_at)
                       OR a.recorded_at_ms < floor(extract(epoch from r.created_at) * 1000)))
                   OR (e.id IS NOT NULL AND (NOT isfinite(e.created_at)
                       OR a.recorded_at_ms < floor(extract(epoch from e.created_at) * 1000)))",
            )
        }
        DbBackend::Sqlite => {
            txn.execute_unprepared("UPDATE sys_events SET retry_count = retry_count WHERE 1 = 0")
                .await?;
            (
                "DROP TRIGGER IF EXISTS outbox_dlq_replay_audit_time_guard",
                "SELECT COUNT(*) AS invalid FROM outbox_dlq_replay_audit a
                 LEFT JOIN owner_operation_receipts r ON replace(lower(CASE WHEN typeof(r.id) = 'blob' THEN hex(r.id) ELSE CAST(r.id AS TEXT) END), '-', '') = replace(a.operation_id, '-', '')
                 LEFT JOIN sys_events e ON replace(lower(CASE WHEN typeof(e.id) = 'blob' THEN hex(e.id) ELSE CAST(e.id AS TEXT) END), '-', '') = replace(a.event_id, '-', '')
                 WHERE a.recorded_at_ms > CAST(ROUND((julianday('now') - 2440587.5) * 86400000) AS INTEGER)
                   OR (r.id IS NOT NULL AND COALESCE(a.recorded_at_ms >= CAST(ROUND((julianday(r.created_at) - 2440587.5) * 86400000) AS INTEGER), 0) = 0)
                   OR (e.id IS NOT NULL AND COALESCE(a.recorded_at_ms >= CAST(ROUND((julianday(e.created_at) - 2440587.5) * 86400000) AS INTEGER), 0) = 0)",
            )
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox replay audit time backend".into(),
            ));
        }
    };
    if install {
        let row = txn
            .query_one_raw(Statement::from_string(backend, invalid_sql))
            .await?
            .ok_or_else(|| {
                DbErr::Migration("outbox replay audit time validation unavailable".into())
            })?;
        if row.try_get::<i64>("", "invalid")? != 0 {
            return Err(DbErr::Migration(
                "invalid historical outbox replay audit time; offline reconciliation required"
                    .into(),
            ));
        }
    }
    txn.execute_unprepared(drop_trigger).await?;
    match backend {
        DbBackend::Postgres if install => {
            txn.execute_unprepared(POSTGRES_REPLAY_AUDIT_TIME_GUARD)
                .await?;
        }
        DbBackend::Postgres => {
            txn.execute_unprepared("DROP FUNCTION IF EXISTS outbox_guard_replay_audit_time()")
                .await?;
        }
        DbBackend::Sqlite if install => {
            txn.execute_unprepared(SQLITE_REPLAY_AUDIT_TIME_GUARD)
                .await?;
        }
        _ => {}
    }
    txn.commit().await
}

pub async fn create_outbox_replay_audit_time_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    set_outbox_replay_audit_time_integrity(manager, true).await
}

pub async fn drop_outbox_replay_audit_time_integrity(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    set_outbox_replay_audit_time_integrity(manager, false).await
}

// Older structural guards contain unqualified relation names. The newer
// lock fences already use TG_TABLE_SCHEMA; pin the older functions to that
// same owner schema, even when the DML caller changes its search_path.
// Explicit pg_temp last prevents PostgreSQL's implicit temp-first lookup.
async fn set_outbox_trigger_schema_fence(
    manager: &SchemaManager<'_>,
    install: bool,
) -> Result<(), DbErr> {
    let db = manager.get_connection();
    match db.get_database_backend() {
        DbBackend::Postgres => {
            let txn = db.begin().await?;
            let action = if install {
                "EXECUTE format('ALTER FUNCTION %I.%I() SET search_path TO pg_catalog, %I, pg_temp', owner_schema, guard_name, owner_schema);"
            } else {
                "EXECUTE format('ALTER FUNCTION %I.%I() RESET search_path', owner_schema, guard_name);"
            };
            // Only the owning schema's known trigger functions are altered.
            // Fence their attached relations before replacing function
            // settings; fail fast if an active writer or DDL owns them.
            txn.execute_unprepared(&format!(r#"
DO $outbox_schema_fence$
DECLARE
    owner_schema text := current_schema();
    guard_name text;
BEGIN
    EXECUTE format('LOCK TABLE %I.sys_events, %I.outbox_dispatch_attempts, %I.outbox_delivery_checkpoints, %I.sys_event_consumers, %I.sys_event_consumer_receipts IN ACCESS EXCLUSIVE MODE NOWAIT',
        owner_schema, owner_schema, owner_schema, owner_schema, owner_schema);
    FOREACH guard_name IN ARRAY ARRAY[
        'outbox_guard_dispatch_attempt',
        'outbox_guard_delivery_checkpoint',
        'outbox_guard_history_parent',
        'outbox_guard_event_envelope',
        'outbox_guard_event_state',
        'outbox_guard_event_retention_age',
        'outbox_guard_consumer_registry',
        'outbox_guard_consumer_receipt'
    ] LOOP
        {action}
    END LOOP;
END $outbox_schema_fence$;
"#)).await?;
            txn.commit().await
        }
        DbBackend::Sqlite => Ok(()), // SQLite guards already use local tables.
        _ => Err(DbErr::Migration(
            "unsupported outbox trigger schema fence backend".into(),
        )),
    }
}

pub async fn create_outbox_trigger_schema_fence(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    set_outbox_trigger_schema_fence(manager, true).await
}

pub async fn drop_outbox_trigger_schema_fence(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    set_outbox_trigger_schema_fence(manager, false).await
}

// The relay prelocks the open attempt before settling the event. Direct
// parent DML must follow the same rule: the later attempt UPDATE and the
// deferred composite FK cannot be allowed to wait with the parent locked.
const POSTGRES_SETTLEMENT_LOCK_FENCE: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_settlement_locks() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
BEGIN
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'outbox attempt settlement requires READ COMMITTED' USING ERRCODE = '23514';
    END IF;
    EXECUTE format('LOCK TABLE %I.outbox_dispatch_attempts IN ROW EXCLUSIVE MODE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format('SELECT 1 FROM %I.outbox_dispatch_attempts WHERE event_id = $1 AND state = ''open'' FOR UPDATE NOWAIT', TG_TABLE_SCHEMA)
        USING OLD.id;
    RETURN NEW;
END $body$;
CREATE TRIGGER outbox_00_settlement_lock_fence BEFORE UPDATE ON sys_events
FOR EACH ROW WHEN (OLD.status = 'pending' AND OLD.claimed_by IS NOT NULL
    AND OLD.claimed_at IS NOT NULL AND NEW.claimed_by IS NULL AND NEW.claimed_at IS NULL)
EXECUTE FUNCTION outbox_guard_settlement_locks();
"#;

async fn set_outbox_settlement_lock_fence(
    manager: &SchemaManager<'_>,
    install: bool,
) -> Result<(), DbErr> {
    let db = manager.get_connection();
    match db.get_database_backend() {
        DbBackend::Postgres => {
            let txn = db.begin().await?;
            txn.execute_unprepared(
                "LOCK TABLE sys_events, outbox_dispatch_attempts IN ACCESS EXCLUSIVE MODE NOWAIT",
            )
            .await?;
            txn.execute_unprepared(
                "DROP TRIGGER IF EXISTS outbox_00_settlement_lock_fence ON sys_events",
            )
            .await?;
            if install {
                txn.execute_unprepared(POSTGRES_SETTLEMENT_LOCK_FENCE)
                    .await?;
            } else {
                txn.execute_unprepared("DROP FUNCTION IF EXISTS outbox_guard_settlement_locks()")
                    .await?;
            }
            txn.commit().await
        }
        DbBackend::Sqlite => Ok(()), // The SQLite writer already serializes settlement.
        _ => Err(DbErr::Migration(
            "unsupported outbox settlement lock fence backend".into(),
        )),
    }
}

pub async fn create_outbox_settlement_lock_fence(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    set_outbox_settlement_lock_fence(manager, true).await
}

pub async fn drop_outbox_settlement_lock_fence(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    set_outbox_settlement_lock_fence(manager, false).await
}

// A wall-clock check alone can admit time-dependent DML after the SQL
// clock has regressed. Consult the same committed floor as database_now.
// PostgreSQL runs this after the structural guards (including ACK's source
// and subscription locks), so the observation follows late admission.
const POSTGRES_RECEIPT_ADMISSION_CLOCK_FENCE: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_receipt_admission_clock() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE floor_ms bigint;
BEGIN
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'outbox receipt/admission clock requires READ COMMITTED' USING ERRCODE = '23514';
    END IF;
    EXECUTE format('LOCK TABLE %I.outbox_temporal_clock IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format('SELECT high_water_ms FROM %I.outbox_temporal_clock WHERE id = 1', TG_TABLE_SCHEMA)
        INTO floor_ms;
    IF floor_ms IS NULL OR floor(extract(epoch FROM clock_timestamp()) * 1000) < floor_ms THEN
        RAISE EXCEPTION 'outbox receipt/admission clock is behind its durable floor' USING ERRCODE = '23514';
    END IF;
    IF TG_OP = 'DELETE' THEN
        RETURN OLD;
    END IF;
    RETURN NEW;
END $body$;
"#;

const RECEIPT_ADMISSION_CLOCK_TRIGGERS: &[(&str, &str, &str)] = &[
    (
        "owner_operation_receipts",
        "outbox_zz_receipt_clock_insert",
        "INSERT",
    ),
    (
        "owner_operation_receipts",
        "outbox_zz_receipt_clock_update",
        "UPDATE",
    ),
    (
        "sys_event_consumers",
        "outbox_zz_registry_clock_insert",
        "INSERT",
    ),
    (
        "sys_event_consumers",
        "outbox_zz_registry_clock_delete",
        "DELETE",
    ),
    (
        "sys_event_consumer_receipts",
        "outbox_zz_ack_clock_insert",
        "INSERT",
    ),
    (
        "outbox_admission_waiters",
        "outbox_zz_waiter_clock_insert",
        "INSERT",
    ),
    (
        "outbox_admission_waiters",
        "outbox_zz_waiter_clock_update",
        "UPDATE",
    ),
];

async fn set_outbox_receipt_and_admission_clock_fence(
    manager: &SchemaManager<'_>,
    install: bool,
    postgres_table_lock: &str,
    triggers: &[(&str, &str, &str)],
) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let backend = txn.get_database_backend();
    match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared(postgres_table_lock).await?;
            txn.execute_unprepared("LOCK TABLE outbox_temporal_clock IN ACCESS SHARE MODE NOWAIT")
                .await?;
            if install {
                txn.execute_unprepared(POSTGRES_RECEIPT_ADMISSION_CLOCK_FENCE)
                    .await?;
            }
        }
        DbBackend::Sqlite => {
            txn.execute_unprepared(
                "UPDATE owner_operation_receipts SET lease_token = lease_token WHERE 1 = 0",
            )
            .await?;
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox receipt/admission clock backend".into(),
            ));
        }
    }
    for (table, name, operation) in triggers {
        let drop = match backend {
            DbBackend::Postgres => format!("DROP TRIGGER IF EXISTS {name} ON {table}"),
            _ => format!("DROP TRIGGER IF EXISTS {name}"),
        };
        txn.execute_unprepared(&drop).await?;
        if install {
            let create = match backend {
                DbBackend::Postgres => format!(
                    "CREATE TRIGGER {name} BEFORE {operation} ON {table} FOR EACH ROW EXECUTE FUNCTION outbox_guard_receipt_admission_clock()"
                ),
                _ => format!(
                    "CREATE TRIGGER {name} BEFORE {operation} ON {table}
                     WHEN NOT EXISTS (SELECT 1 FROM outbox_temporal_clock
                         WHERE id = 1 AND typeof(high_water_ms) = 'integer'
                         AND high_water_ms <= CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER))
                     BEGIN SELECT RAISE(ABORT, 'outbox receipt/admission clock is behind its durable floor'); END"
                ),
            };
            txn.execute_unprepared(&create).await?;
        }
    }
    if backend == DbBackend::Postgres && !install {
        txn.execute_unprepared("DROP FUNCTION IF EXISTS outbox_guard_receipt_admission_clock()")
            .await?;
    }
    txn.commit().await
}

const RECEIPT_ADMISSION_CLOCK_TABLE_LOCK: &str = "LOCK TABLE sys_event_consumers, sys_event_consumer_receipts, owner_operation_receipts, outbox_admission_waiters IN ACCESS EXCLUSIVE MODE NOWAIT";

pub async fn create_outbox_receipt_and_admission_clock_fence(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    set_outbox_receipt_and_admission_clock_fence(
        manager,
        true,
        RECEIPT_ADMISSION_CLOCK_TABLE_LOCK,
        RECEIPT_ADMISSION_CLOCK_TRIGGERS,
    )
    .await
}

pub async fn drop_outbox_receipt_and_admission_clock_fence(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    set_outbox_receipt_and_admission_clock_fence(
        manager,
        false,
        RECEIPT_ADMISSION_CLOCK_TABLE_LOCK,
        RECEIPT_ADMISSION_CLOCK_TRIGGERS,
    )
    .await
}

/// Installs the shared command receipt schema and its clock fences on an owner database.
pub async fn prepare_owner_operation_receipt_schema(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    let transaction = manager.get_connection().begin().await?;
    let schema = SchemaManager::new(&transaction);
    create_owner_operation_receipts_table(&schema).await?;
    create_outbox_temporal_clock(&schema).await?;
    create_outbox_temporal_clock_integrity(&schema).await?;
    create_outbox_owner_receipt_integrity(&schema).await?;
    let owner_triggers = RECEIPT_ADMISSION_CLOCK_TRIGGERS
        .iter()
        .copied()
        .filter(|(table, _, _)| *table == "owner_operation_receipts")
        .collect::<Vec<_>>();
    set_outbox_receipt_and_admission_clock_fence(
        &schema,
        true,
        "LOCK TABLE owner_operation_receipts IN ACCESS EXCLUSIVE MODE NOWAIT",
        &owner_triggers,
    )
    .await?;
    if schema.get_database_backend() == DbBackend::Postgres {
        transaction
            .execute_unprepared(POSTGRES_POLICY_RELATION_LOCK_FENCES)
            .await?;
        transaction
            .execute_unprepared(
                "DROP TRIGGER IF EXISTS outbox_00_policy_relation_lock_fence ON owner_operation_receipts;
                 CREATE TRIGGER outbox_00_policy_relation_lock_fence BEFORE DELETE ON owner_operation_receipts
                 FOR EACH ROW EXECUTE FUNCTION outbox_guard_policy_relation_locks()",
            )
            .await?;
    }
    transaction.commit().await
}

// Check winning source inserts rather than INSERT attempts that may resolve
// to DO NOTHING. State updates need fresh clock authority even when no
// dispatch attempt exists (unpublished release, legacy ACK, DLQ replay).
const POSTGRES_EVENT_CLOCK_FENCE: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_event_clock() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE
    floor_ms bigint;
    now_at timestamptz;
BEGIN
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'outbox event clock requires READ COMMITTED' USING ERRCODE = '23514';
    END IF;
    EXECUTE format('LOCK TABLE %I.outbox_temporal_clock IN ACCESS SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format('SELECT high_water_ms FROM %I.outbox_temporal_clock WHERE id = 1', TG_TABLE_SCHEMA)
        INTO floor_ms;
    now_at := clock_timestamp();
    IF floor_ms IS NULL OR floor_ms < 0 OR floor(extract(epoch FROM now_at) * 1000) < floor_ms THEN
        RAISE EXCEPTION 'outbox event clock is behind its durable floor' USING ERRCODE = '23514';
    END IF;
    IF NEW.created_at IS NULL OR NOT isfinite(NEW.created_at) OR NEW.created_at > now_at THEN
        RAISE EXCEPTION 'invalid outbox event creation time' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $body$;
CREATE TRIGGER outbox_zz_event_clock_insert AFTER INSERT ON sys_events
FOR EACH ROW EXECUTE FUNCTION outbox_guard_event_clock();
CREATE TRIGGER outbox_zz_event_clock_update BEFORE UPDATE ON sys_events
FOR EACH ROW WHEN (ROW(NEW.status, NEW.retry_count, NEW.next_attempt_at, NEW.last_error,
    NEW.claimed_by, NEW.claimed_at, NEW.dispatched_at, NEW.replay_generation)
    IS DISTINCT FROM ROW(OLD.status, OLD.retry_count, OLD.next_attempt_at, OLD.last_error,
    OLD.claimed_by, OLD.claimed_at, OLD.dispatched_at, OLD.replay_generation))
EXECUTE FUNCTION outbox_guard_event_clock();
"#;

const SQLITE_EVENT_CLOCK_FENCE: &str = r#"
CREATE TRIGGER outbox_zz_event_clock_insert AFTER INSERT ON sys_events
BEGIN
    SELECT CASE WHEN NOT EXISTS (SELECT 1 FROM outbox_temporal_clock WHERE id = 1
        AND typeof(high_water_ms) = 'integer' AND high_water_ms >= 0
        AND high_water_ms <= CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER))
        THEN RAISE(ABORT, 'outbox event clock is behind its durable floor') END;
    SELECT CASE WHEN julianday(NEW.created_at) IS NULL OR julianday(NEW.created_at) > julianday('now')
        THEN RAISE(ABORT, 'invalid outbox event creation time') END;
END;
CREATE TRIGGER outbox_zz_event_clock_update BEFORE UPDATE ON sys_events
WHEN NEW.status IS NOT OLD.status OR NEW.retry_count IS NOT OLD.retry_count
    OR NEW.next_attempt_at IS NOT OLD.next_attempt_at OR NEW.last_error IS NOT OLD.last_error
    OR NEW.claimed_by IS NOT OLD.claimed_by OR NEW.claimed_at IS NOT OLD.claimed_at
    OR NEW.dispatched_at IS NOT OLD.dispatched_at OR NEW.replay_generation IS NOT OLD.replay_generation
BEGIN
    SELECT CASE WHEN NOT EXISTS (SELECT 1 FROM outbox_temporal_clock WHERE id = 1
        AND typeof(high_water_ms) = 'integer' AND high_water_ms >= 0
        AND high_water_ms <= CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER))
        THEN RAISE(ABORT, 'outbox event clock is behind its durable floor') END;
    SELECT CASE WHEN julianday(NEW.created_at) IS NULL OR julianday(NEW.created_at) > julianday('now')
        THEN RAISE(ABORT, 'invalid outbox event creation time') END;
END;
"#;

async fn set_outbox_event_clock_fence(
    manager: &SchemaManager<'_>,
    install: bool,
) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let backend = txn.get_database_backend();
    match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared("LOCK TABLE sys_events IN ACCESS EXCLUSIVE MODE NOWAIT")
                .await?;
            txn.execute_unprepared("LOCK TABLE outbox_temporal_clock IN ACCESS SHARE MODE NOWAIT")
                .await?;
        }
        DbBackend::Sqlite => {
            txn.execute_unprepared("UPDATE sys_events SET retry_count = retry_count WHERE 1 = 0")
                .await?;
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox event clock backend".into(),
            ));
        }
    }
    for trigger in [
        "outbox_zz_event_clock_insert",
        "outbox_zz_event_clock_update",
    ] {
        let sql = match backend {
            DbBackend::Postgres => format!("DROP TRIGGER IF EXISTS {trigger} ON sys_events"),
            _ => format!("DROP TRIGGER IF EXISTS {trigger}"),
        };
        txn.execute_unprepared(&sql).await?;
    }
    match (backend, install) {
        (DbBackend::Postgres, true) => txn.execute_unprepared(POSTGRES_EVENT_CLOCK_FENCE).await?,
        (DbBackend::Postgres, false) => {
            txn.execute_unprepared("DROP FUNCTION IF EXISTS outbox_guard_event_clock()")
                .await?
        }
        (DbBackend::Sqlite, true) => txn.execute_unprepared(SQLITE_EVENT_CLOCK_FENCE).await?,
        _ => return txn.commit().await,
    };
    txn.commit().await
}

pub async fn create_outbox_event_clock_fence(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    set_outbox_event_clock_fence(manager, true).await
}

pub async fn drop_outbox_event_clock_fence(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    set_outbox_event_clock_fence(manager, false).await
}

// A replay creates an immutable obligation for the consumed generation.
// The deferred FK allows the existing source -> audit write order, but
// rejects an outer commit which omits the matching permanent audit.
const POSTGRES_REPLAY_AUDIT_OBLIGATION: &str = r#"
CREATE OR REPLACE FUNCTION outbox_capture_replay_obligation() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE affected bigint;
BEGIN
    EXECUTE format('LOCK TABLE %I.outbox_replay_obligations, %I.outbox_dlq_replay_audit IN ROW EXCLUSIVE MODE NOWAIT', TG_TABLE_SCHEMA, TG_TABLE_SCHEMA);
    EXECUTE format('INSERT INTO %I.outbox_replay_obligations (event_id, replay_generation) VALUES ($1, $2)', TG_TABLE_SCHEMA)
        USING OLD.id::text, OLD.replay_generation;
    GET DIAGNOSTICS affected = ROW_COUNT;
    IF affected <> 1 THEN
        RAISE EXCEPTION 'outbox replay obligation was not captured' USING ERRCODE = '23514';
    END IF;
    RETURN NULL;
END $body$;

CREATE OR REPLACE FUNCTION outbox_guard_replay_obligation() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE source_id uuid;
BEGIN
    IF TG_OP <> 'INSERT' THEN
        RAISE EXCEPTION 'outbox replay obligation is immutable' USING ERRCODE = '23514';
    END IF;
    EXECUTE format('LOCK TABLE %I.sys_events IN ROW SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format('SELECT id FROM %I.sys_events WHERE id = $1::uuid AND status = ''pending'' AND claimed_by IS NULL AND claimed_at IS NULL AND replay_generation = $2 + 1 FOR UPDATE NOWAIT', TG_TABLE_SCHEMA)
        INTO source_id USING NEW.event_id, NEW.replay_generation;
    IF source_id IS NULL OR source_id::text IS DISTINCT FROM NEW.event_id THEN
        RAISE EXCEPTION 'outbox replay obligation requires requeued source' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $body$;
CREATE TRIGGER outbox_capture_replay_obligation AFTER UPDATE ON sys_events
FOR EACH ROW WHEN (OLD.status = 'failed' AND NEW.status = 'pending')
EXECUTE FUNCTION outbox_capture_replay_obligation();
CREATE TRIGGER outbox_replay_obligation_guard BEFORE INSERT OR UPDATE OR DELETE ON outbox_replay_obligations
FOR EACH ROW EXECUTE FUNCTION outbox_guard_replay_obligation();
CREATE TRIGGER outbox_replay_obligation_no_truncate BEFORE TRUNCATE ON outbox_replay_obligations
FOR EACH STATEMENT EXECUTE FUNCTION outbox_guard_replay_obligation();
"#;

const SQLITE_REPLAY_AUDIT_OBLIGATION: &str = r#"
CREATE TRIGGER outbox_capture_replay_obligation AFTER UPDATE ON sys_events
WHEN OLD.status = 'failed' AND NEW.status = 'pending'
BEGIN
    SELECT CASE WHEN NOT EXISTS (SELECT 1 FROM pragma_foreign_keys WHERE foreign_keys = 1)
        THEN RAISE(ABORT, 'outbox replay requires SQLite foreign keys') END;
    INSERT INTO outbox_replay_obligations (event_id, replay_generation)
    SELECT lower(substr(hex_uuid,1,8) || '-' || substr(hex_uuid,9,4) || '-' ||
        substr(hex_uuid,13,4) || '-' || substr(hex_uuid,17,4) || '-' || substr(hex_uuid,21,12)), OLD.replay_generation
    FROM (SELECT replace(lower(CASE WHEN typeof(OLD.id) = 'blob' THEN hex(OLD.id) ELSE CAST(OLD.id AS TEXT) END), '-', '') AS hex_uuid);
    SELECT CASE WHEN NOT EXISTS (SELECT 1 FROM outbox_replay_obligations o
        WHERE replace(o.event_id, '-', '') = replace(lower(CASE WHEN typeof(OLD.id) = 'blob' THEN hex(OLD.id) ELSE CAST(OLD.id AS TEXT) END), '-', '')
          AND o.replay_generation = OLD.replay_generation)
        THEN RAISE(ABORT, 'outbox replay obligation was not captured') END;
END;
CREATE TRIGGER outbox_replay_obligation_insert_guard BEFORE INSERT ON outbox_replay_obligations
WHEN EXISTS (SELECT 1 FROM outbox_replay_obligations WHERE event_id = NEW.event_id AND replay_generation = NEW.replay_generation)
 OR NOT EXISTS (SELECT 1 FROM sys_events e WHERE
    replace(lower(CASE WHEN typeof(e.id) = 'blob' THEN hex(e.id) ELSE CAST(e.id AS TEXT) END), '-', '') = replace(NEW.event_id, '-', '')
    AND e.status = 'pending' AND e.claimed_by IS NULL AND e.claimed_at IS NULL
    AND e.replay_generation = NEW.replay_generation + 1)
BEGIN SELECT RAISE(ABORT, 'outbox replay obligation requires unique requeued source'); END;
CREATE TRIGGER outbox_replay_obligation_update_guard BEFORE UPDATE ON outbox_replay_obligations
BEGIN SELECT RAISE(ABORT, 'outbox replay obligation is immutable'); END;
CREATE TRIGGER outbox_replay_obligation_delete_guard BEFORE DELETE ON outbox_replay_obligations
BEGIN SELECT RAISE(ABORT, 'outbox replay obligation is immutable'); END;
"#;

async fn set_outbox_replay_audit_obligation(
    manager: &SchemaManager<'_>,
    install: bool,
) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let nested = SchemaManager::new(&txn);
    let backend = txn.get_database_backend();
    match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared(
                "LOCK TABLE sys_events, outbox_dlq_replay_audit IN ACCESS EXCLUSIVE MODE NOWAIT",
            )
            .await?;
            if nested.has_table("outbox_replay_obligations").await? {
                txn.execute_unprepared(
                    "LOCK TABLE outbox_replay_obligations IN ACCESS EXCLUSIVE MODE NOWAIT",
                )
                .await?;
            }
            txn.execute_unprepared(
                "DROP TRIGGER IF EXISTS outbox_capture_replay_obligation ON sys_events",
            )
            .await?;
        }
        DbBackend::Sqlite => {
            txn.execute_unprepared("UPDATE sys_events SET retry_count = retry_count WHERE 1 = 0")
                .await?;
            if install {
                let row = txn
                    .query_one_raw(Statement::from_string(backend, "PRAGMA foreign_keys"))
                    .await?
                    .ok_or_else(|| {
                        DbErr::Migration("outbox replay requires SQLite foreign keys".into())
                    })?;
                if row.try_get::<i64>("", "foreign_keys")? != 1 {
                    return Err(DbErr::Migration(
                        "outbox replay requires SQLite foreign keys".into(),
                    ));
                }
            }
            txn.execute_unprepared("DROP TRIGGER IF EXISTS outbox_capture_replay_obligation")
                .await?;
        }
        _ => {
            return Err(DbErr::Migration(
                "unsupported outbox replay obligation backend".into(),
            ));
        }
    }
    if !install {
        txn.execute_unprepared("DROP TABLE IF EXISTS outbox_replay_obligations")
            .await?;
        if backend == DbBackend::Postgres {
            txn.execute_unprepared("DROP FUNCTION IF EXISTS outbox_capture_replay_obligation(); DROP FUNCTION IF EXISTS outbox_guard_replay_obligation()").await?;
        }
        return txn.commit().await;
    }
    let without_rowid = if backend == DbBackend::Sqlite {
        " WITHOUT ROWID"
    } else {
        ""
    };
    txn.execute_unprepared(&format!(
        "CREATE TABLE IF NOT EXISTS outbox_replay_obligations (
            event_id TEXT NOT NULL,
            replay_generation BIGINT NOT NULL CHECK (replay_generation >= 0 AND replay_generation < 9223372036854775807),
            PRIMARY KEY (event_id, replay_generation),
            CONSTRAINT outbox_replay_requires_audit_fk FOREIGN KEY (event_id, replay_generation)
                REFERENCES outbox_dlq_replay_audit(event_id, replay_generation)
                DEFERRABLE INITIALLY DEFERRED
        ){without_rowid}"
    )).await?;
    // Reinstallation never resets existing obligations or backfills
    // unaudited historical generations.
    let row = txn.query_one_raw(Statement::from_string(backend,
        "SELECT COUNT(*) AS count FROM outbox_replay_obligations o LEFT JOIN outbox_dlq_replay_audit a ON a.event_id = o.event_id AND a.replay_generation = o.replay_generation WHERE a.event_id IS NULL",
    )).await?.ok_or_else(|| DbErr::Migration("outbox replay obligation validation unavailable".into()))?;
    if row.try_get::<i64>("", "count")? != 0 {
        return Err(DbErr::Migration(
            "outbox replay obligation lacks audit; offline reconciliation required".into(),
        ));
    }
    match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared("DROP TRIGGER IF EXISTS outbox_replay_obligation_guard ON outbox_replay_obligations; DROP TRIGGER IF EXISTS outbox_replay_obligation_no_truncate ON outbox_replay_obligations").await?;
            txn.execute_unprepared(POSTGRES_REPLAY_AUDIT_OBLIGATION)
                .await?;
        }
        DbBackend::Sqlite => {
            for trigger in [
                "outbox_replay_obligation_insert_guard",
                "outbox_replay_obligation_update_guard",
                "outbox_replay_obligation_delete_guard",
            ] {
                txn.execute_unprepared(&format!("DROP TRIGGER IF EXISTS {trigger}"))
                    .await?;
            }
            txn.execute_unprepared(SQLITE_REPLAY_AUDIT_OBLIGATION)
                .await?;
        }
        _ => unreachable!(),
    }
    txn.commit().await
}

pub async fn create_outbox_replay_audit_obligation(
    manager: &SchemaManager<'_>,
) -> Result<(), DbErr> {
    set_outbox_replay_audit_obligation(manager, true).await
}

pub async fn drop_outbox_replay_audit_obligation(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    set_outbox_replay_audit_obligation(manager, false).await
}
