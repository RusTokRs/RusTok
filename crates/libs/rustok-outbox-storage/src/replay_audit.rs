//! Durable evidence for committed operator requeues. No independent transaction.
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, DbErr, Statement};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::idempotency::{self, Lease, OwnerOperationScope};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplayAuditIdentity {
    pub operation_id: Uuid,
    pub event_id: Uuid,
    pub tenant_id: Uuid,
    pub actor_id: Uuid,
    pub client_id: Option<Uuid>,
    /// Generation consumed by FAILED -> PENDING.
    pub generation: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplayAuditRecord {
    identity: ReplayAuditIdentity,
    recorded_at_ms: i64,
}

fn invalid() -> DbErr {
    DbErr::Custom("outbox DLQ replay audit write or readback mismatch".into())
}

/// The deployed request fingerprint is shared by HTTP admission and audit
/// verification. Keep its fields, value types and serialization stable.
pub fn request(
    event_id: Uuid,
    actor_id: Uuid,
    client_id: Option<Uuid>,
    generation: i64,
) -> serde_json::Value {
    serde_json::json!({"event_id": event_id, "actor_id": actor_id, "client_id": client_id, "replay_generation": generation})
}

async fn verify_authority(
    txn: &DatabaseTransaction,
    lease: Lease,
    identity: ReplayAuditIdentity,
) -> Result<(), DbErr> {
    if lease.operation_id != identity.operation_id {
        return Err(invalid());
    }
    idempotency::verify_processing_request(
        txn,
        lease,
        OwnerOperationScope::Tenant(identity.tenant_id),
        "outbox",
        "dlq-replay",
        &request(
            identity.event_id,
            identity.actor_id,
            identity.client_id,
            identity.generation,
        ),
    )
    .await
    .map_err(|_| invalid())
}

/// Caller holds the exact processing receipt before the source row, and has
/// requeued the source in this transaction. Never call after commit.
pub async fn append(
    txn: &DatabaseTransaction,
    lease: Lease,
    identity: ReplayAuditIdentity,
) -> Result<ReplayAuditRecord, DbErr> {
    if identity.operation_id.is_nil()
        || identity.event_id.is_nil()
        || identity.tenant_id.is_nil()
        || identity.actor_id.is_nil()
        || identity.client_id.is_some_and(|id| id.is_nil())
        || identity.generation < 0
        || identity.generation == i64::MAX
    {
        return Err(invalid());
    }
    verify_authority(txn, lease, identity).await?;
    let backend = txn.get_database_backend();
    let sql = match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared(
                "LOCK TABLE outbox_dlq_replay_audit IN ROW EXCLUSIVE MODE NOWAIT",
            )
            .await?;
            txn.execute_unprepared("LOCK TABLE outbox_temporal_clock IN ACCESS SHARE MODE NOWAIT")
                .await?;
            "INSERT INTO outbox_dlq_replay_audit (operation_id,event_id,tenant_id,actor_id,client_id,replay_generation,recorded_at_ms) VALUES ($1,$2,$3,$4,$5,$6,$7)"
        }
        DbBackend::Sqlite => {
            "INSERT INTO outbox_dlq_replay_audit (operation_id,event_id,tenant_id,actor_id,client_id,replay_generation,recorded_at_ms) VALUES (?1,?2,?3,?4,?5,?6,?7)"
        }
        _ => return Err(invalid()),
    };
    let recorded_at_ms = crate::database_now(txn).await?.timestamp_millis();
    let result = txn
        .execute_raw(Statement::from_sql_and_values(
            backend,
            sql,
            [
                identity.operation_id.to_string().into(),
                identity.event_id.to_string().into(),
                identity.tenant_id.to_string().into(),
                identity.actor_id.to_string().into(),
                identity.client_id.map(|id| id.to_string()).into(),
                identity.generation.into(),
                recorded_at_ms.into(),
            ],
        ))
        .await?;
    if result.rows_affected() != 1 {
        return Err(invalid());
    }
    let record = ReplayAuditRecord {
        identity,
        recorded_at_ms,
    };
    verify(txn, &record).await?;
    verify_authority(txn, lease, identity).await?;
    Ok(record)
}

/// Independently compare every persisted audit field before owner commit.
pub async fn verify(txn: &DatabaseTransaction, record: &ReplayAuditRecord) -> Result<(), DbErr> {
    let backend = txn.get_database_backend();
    let sql = match backend {
        DbBackend::Postgres => {
            "SELECT operation_id,event_id,tenant_id,actor_id,client_id,replay_generation,recorded_at_ms FROM outbox_dlq_replay_audit WHERE operation_id = $1"
        }
        DbBackend::Sqlite => {
            "SELECT operation_id,event_id,tenant_id,actor_id,client_id,replay_generation,recorded_at_ms FROM outbox_dlq_replay_audit WHERE operation_id = ?1"
        }
        _ => return Err(invalid()),
    };
    let id = &record.identity;
    let row = txn
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            sql,
            [id.operation_id.to_string().into()],
        ))
        .await?
        .ok_or_else(invalid)?;
    if row.try_get::<String>("", "operation_id")? != id.operation_id.to_string()
        || row.try_get::<String>("", "event_id")? != id.event_id.to_string()
        || row.try_get::<String>("", "tenant_id")? != id.tenant_id.to_string()
        || row.try_get::<String>("", "actor_id")? != id.actor_id.to_string()
        || row.try_get::<Option<String>>("", "client_id")? != id.client_id.map(|v| v.to_string())
        || row.try_get::<i64>("", "replay_generation")? != id.generation
        || row.try_get::<i64>("", "recorded_at_ms")? != record.recorded_at_ms
    {
        return Err(invalid());
    }
    Ok(())
}

/// A retained successful command must still have its permanent audit witness.
/// Join the exact owner receipt, rather than accepting another command's audit
/// for the same source generation. No live source row is required after pruning.
pub async fn verify_retained_success(
    txn: &DatabaseTransaction,
    receipt_key: &str,
    tenant_id: Uuid,
    actor_id: Uuid,
    client_id: Option<Uuid>,
    event_id: Uuid,
    generation: i64,
) -> Result<(), DbErr> {
    let backend = txn.get_database_backend();
    let sql = match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared(
                "LOCK TABLE owner_operation_receipts, outbox_dlq_replay_audit IN ACCESS SHARE MODE NOWAIT",
            ).await?;
            "SELECT a.client_id FROM outbox_dlq_replay_audit a
             JOIN owner_operation_receipts r ON r.id::text = a.operation_id
             WHERE r.scope_key = $1 AND r.owner_slug = 'outbox'
               AND r.operation = 'dlq-replay' AND r.idempotency_key = $2
               AND r.status = 'completed' AND r.tenant_id::text = a.tenant_id
               AND a.tenant_id = $3 AND a.actor_id = $4
               AND a.event_id = $5 AND a.replay_generation = $6"
        }
        DbBackend::Sqlite => {
            "SELECT a.client_id FROM outbox_dlq_replay_audit a
             JOIN owner_operation_receipts r
               ON replace(lower(CASE WHEN typeof(r.id) = 'blob' THEN hex(r.id) ELSE CAST(r.id AS TEXT) END), '-', '') = replace(a.operation_id, '-', '')
             WHERE r.scope_key = ?1 AND r.owner_slug = 'outbox'
               AND r.operation = 'dlq-replay' AND r.idempotency_key = ?2
               AND r.status = 'completed'
               AND replace(lower(CASE WHEN typeof(r.tenant_id) = 'blob' THEN hex(r.tenant_id) ELSE CAST(r.tenant_id AS TEXT) END), '-', '') = replace(a.tenant_id, '-', '')
               AND a.tenant_id = ?3 AND a.actor_id = ?4
               AND a.event_id = ?5 AND a.replay_generation = ?6"
        }
        _ => return Err(invalid()),
    };
    let row = txn
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            sql,
            [
                format!("tenant:{tenant_id}").into(),
                receipt_key.to_string().into(),
                tenant_id.to_string().into(),
                actor_id.to_string().into(),
                event_id.to_string().into(),
                generation.into(),
            ],
        ))
        .await?
        .ok_or_else(invalid)?;
    if row.try_get::<Option<String>>("", "client_id")? != client_id.map(|id| id.to_string()) {
        return Err(invalid());
    }
    Ok(())
}

/// Per-event history preservation witness. Never log the projected history.
/// The source row must already be locked by the caller (SQLite: writer
/// reservation); normal attempt, checkpoint and ACK writers share that fence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplayHistorySnapshot {
    attempts: [u8; 32],
    checkpoint: [u8; 32],
    consumer_receipts: [u8; 32],
    attempt_settlements: [u8; 32],
    primary_attempts: [u8; 32],
}

const HISTORY_PAGE_SIZE: usize = 256;

// Hash complete, length-framed row projections in unique key order. Keyset
// pages bound application memory independently of the number of replay cycles
// or consumer subscriptions. This is a transaction-local comparison, not
// an externally authenticated audit digest.
async fn history_digest(
    txn: &DatabaseTransaction,
    event_id: Uuid,
    table: &str,
    parent: &str,
    key: &str,
    sqlite_key: &str,
    sqlite_row: &str,
) -> Result<[u8; 32], DbErr> {
    let backend = txn.get_database_backend();
    let (key, row, first, second) = match backend {
        DbBackend::Postgres => (
            format!("({key}) COLLATE \"C\""),
            "row_to_json(h)::text".to_string(),
            "$1",
            "$2",
        ),
        DbBackend::Sqlite => (
            format!("({sqlite_key}) COLLATE BINARY"),
            sqlite_row.to_string(),
            "?1",
            "?2",
        ),
        _ => return Err(invalid()),
    };
    let sql = format!(
        "SELECT history_key, witness FROM (
            SELECT {key} AS history_key, {row} AS witness
            FROM {table} h WHERE {parent} = {first}
         ) AS history
         WHERE CAST({second} AS TEXT) IS NULL OR history_key > {second}
         ORDER BY history_key LIMIT {HISTORY_PAGE_SIZE}"
    );
    let mut digest = Sha256::new();
    let mut cursor: Option<String> = None;
    loop {
        let rows = txn
            .query_all_raw(Statement::from_sql_and_values(
                backend,
                sql.clone(),
                [event_id.into(), cursor.clone().into()],
            ))
            .await?;
        let count = rows.len();
        for row in rows {
            let next: String = row.try_get("", "history_key")?;
            if cursor.as_deref() == Some(next.as_str()) {
                return Err(invalid());
            }
            let witness: String = row.try_get("", "witness")?;
            digest.update((witness.len() as u64).to_be_bytes());
            digest.update(witness.as_bytes());
            cursor = Some(next);
        }
        if count < HISTORY_PAGE_SIZE {
            break;
        }
    }
    Ok(digest.finalize().into())
}

impl ReplayHistorySnapshot {
    /// Capture the exact event's attempt, route/checkpoint, consumer ACK,
    /// settlement and primary-attribution history, including absence.
    /// Reserve only the read relation modes.
    pub async fn capture(txn: &DatabaseTransaction, event_id: Uuid) -> Result<Self, DbErr> {
        if txn.get_database_backend() == DbBackend::Postgres {
            txn.execute_unprepared(
                "LOCK TABLE outbox_dispatch_attempts, outbox_delivery_checkpoints, sys_event_consumer_receipts, outbox_attempt_settlements, outbox_primary_attempts IN ACCESS SHARE MODE NOWAIT",
            ).await?;
        }
        Ok(Self {
            attempts: history_digest(
                txn, event_id, "outbox_dispatch_attempts", "event_id", "id::text",
                "typeof(id) || ':' || hex(id)",
                "json_array(typeof(id), hex(id), typeof(event_id), hex(event_id), claim_token, started_at, finished_at, state)",
            ).await?,
            checkpoint: history_digest(
                txn, event_id, "outbox_delivery_checkpoints", "event_id", "event_id::text",
                "typeof(event_id) || ':' || hex(event_id)",
                "json_array(typeof(event_id), hex(event_id), route_key, local_required, primary_confirmed_at)",
            ).await?,
            consumer_receipts: history_digest(
                txn, event_id, "sys_event_consumer_receipts", "outbox_event_id", "consumer_key",
                "consumer_key",
                "json_array(typeof(outbox_event_id), hex(outbox_event_id), consumer_key, event_type, acknowledged_at)",
            ).await?,
            attempt_settlements: history_digest(
                txn, event_id, "outbox_attempt_settlements", "event_id", "attempt_id::text",
                "typeof(attempt_id) || ':' || hex(attempt_id)",
                "json_array(typeof(attempt_id), hex(attempt_id), typeof(event_id), hex(event_id), expected_state)",
            ).await?,
            primary_attempts: history_digest(
                txn, event_id, "outbox_primary_attempts", "event_id", "event_id::text",
                "typeof(event_id) || ':' || hex(event_id)",
                "json_array(typeof(event_id), hex(event_id), typeof(attempt_id), hex(attempt_id), legacy_inferred)",
            ).await?,
        })
    }

    pub async fn verify(&self, txn: &DatabaseTransaction, event_id: Uuid) -> Result<(), DbErr> {
        if Self::capture(txn, event_id).await? != *self {
            return Err(DbErr::Custom(
                "outbox DLQ replay changed delivery history".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{Database, TransactionTrait};

    // Isolate the witness from schema guards: even a same-transaction write
    // that bypasses those guards must not pass replay's history comparison.
    #[tokio::test]
    async fn sqlite_replay_witness_covers_settlement_and_primary_identity() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let txn = db.begin().await.unwrap();
        for sql in [
            "CREATE TABLE outbox_dispatch_attempts (id UUID PRIMARY KEY, event_id UUID, claim_token TEXT, started_at TEXT, finished_at TEXT, state TEXT)",
            "CREATE TABLE outbox_delivery_checkpoints (event_id UUID PRIMARY KEY, route_key TEXT, local_required BOOLEAN, primary_confirmed_at TEXT)",
            "CREATE TABLE sys_event_consumer_receipts (outbox_event_id UUID, consumer_key TEXT, event_type TEXT, acknowledged_at TEXT, PRIMARY KEY (outbox_event_id, consumer_key))",
            "CREATE TABLE outbox_attempt_settlements (attempt_id UUID PRIMARY KEY, event_id UUID, expected_state TEXT)",
            "CREATE TABLE outbox_primary_attempts (event_id UUID PRIMARY KEY, attempt_id UUID, legacy_inferred BOOLEAN)",
        ] {
            txn.execute_unprepared(sql).await.unwrap();
        }
        let event_id = Uuid::new_v4();
        let attempt_id = Uuid::new_v4();
        let absent = ReplayHistorySnapshot::capture(&txn, event_id)
            .await
            .unwrap();
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO outbox_attempt_settlements VALUES (?1, ?2, 'uncertain')",
            [attempt_id.into(), event_id.into()],
        ))
        .await
        .unwrap();
        assert!(absent.verify(&txn, event_id).await.is_err());
        let settlement_only = ReplayHistorySnapshot::capture(&txn, event_id)
            .await
            .unwrap();
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO outbox_primary_attempts VALUES (?1, ?2, false)",
            [event_id.into(), attempt_id.into()],
        ))
        .await
        .unwrap();
        assert!(settlement_only.verify(&txn, event_id).await.is_err());
        let history = ReplayHistorySnapshot::capture(&txn, event_id)
            .await
            .unwrap();
        for sql in [
            "UPDATE outbox_attempt_settlements SET expected_state = 'confirmed'",
            "UPDATE outbox_primary_attempts SET legacy_inferred = true",
            "UPDATE outbox_primary_attempts SET attempt_id = randomblob(16)",
            "DELETE FROM outbox_attempt_settlements",
            "DELETE FROM outbox_primary_attempts",
        ] {
            let nested = txn.begin().await.unwrap();
            nested.execute_unprepared(sql).await.unwrap();
            assert!(history.verify(&nested, event_id).await.is_err(), "{sql}");
            nested.rollback().await.unwrap();
            history.verify(&txn, event_id).await.unwrap();
        }
        let other_event = Uuid::new_v4();
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO outbox_attempt_settlements VALUES (?1, ?2, 'confirmed')",
            [Uuid::new_v4().into(), other_event.into()],
        ))
        .await
        .unwrap();
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO outbox_primary_attempts VALUES (?1, ?2, true)",
            [other_event.into(), Uuid::new_v4().into()],
        ))
        .await
        .unwrap();
        history.verify(&txn, event_id).await.unwrap();
        txn.rollback().await.unwrap();
    }
}
