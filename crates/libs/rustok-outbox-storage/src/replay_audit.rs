//! Durable evidence for committed operator requeues. No independent transaction.
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, DbErr, Statement};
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
pub fn request(event_id: Uuid, actor_id: Uuid, client_id: Option<Uuid>, generation: i64) -> serde_json::Value {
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
        txn, lease, OwnerOperationScope::Tenant(identity.tenant_id), "outbox", "dlq-replay",
        &request(identity.event_id, identity.actor_id, identity.client_id, identity.generation),
    ).await.map_err(|_| invalid())
}

/// Caller holds the exact processing receipt before the source row, and has
/// requeued the source in this transaction. Never call after commit.
pub async fn append(
    txn: &DatabaseTransaction,
    lease: Lease,
    identity: ReplayAuditIdentity,
) -> Result<ReplayAuditRecord, DbErr> {
    if identity.operation_id.is_nil() || identity.event_id.is_nil()
        || identity.tenant_id.is_nil() || identity.actor_id.is_nil()
        || identity.client_id.is_some_and(|id| id.is_nil())
        || identity.generation < 0 || identity.generation == i64::MAX
    {
        return Err(invalid());
    }
    verify_authority(txn, lease, identity).await?;
    let backend = txn.get_database_backend();
    let sql = match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared("LOCK TABLE outbox_dlq_replay_audit IN ROW EXCLUSIVE MODE NOWAIT").await?;
            txn.execute_unprepared("LOCK TABLE outbox_temporal_clock IN ACCESS SHARE MODE NOWAIT").await?;
            "INSERT INTO outbox_dlq_replay_audit (operation_id,event_id,tenant_id,actor_id,client_id,replay_generation,recorded_at_ms) VALUES ($1,$2,$3,$4,$5,$6,$7)"
        }
        DbBackend::Sqlite => "INSERT INTO outbox_dlq_replay_audit (operation_id,event_id,tenant_id,actor_id,client_id,replay_generation,recorded_at_ms) VALUES (?1,?2,?3,?4,?5,?6,?7)",
        _ => return Err(invalid()),
    };
    let recorded_at_ms = crate::database_now(txn).await?.timestamp_millis();
    let result = txn.execute_raw(Statement::from_sql_and_values(backend, sql, [
        identity.operation_id.to_string().into(), identity.event_id.to_string().into(),
        identity.tenant_id.to_string().into(), identity.actor_id.to_string().into(),
        identity.client_id.map(|id| id.to_string()).into(), identity.generation.into(),
        recorded_at_ms.into(),
    ])).await?;
    if result.rows_affected() != 1 {
        return Err(invalid());
    }
    let record = ReplayAuditRecord { identity, recorded_at_ms };
    verify(txn, &record).await?;
    verify_authority(txn, lease, identity).await?;
    Ok(record)
}

/// Independently compare every persisted audit field before owner commit.
pub async fn verify(txn: &DatabaseTransaction, record: &ReplayAuditRecord) -> Result<(), DbErr> {
    let backend = txn.get_database_backend();
    let sql = match backend {
        DbBackend::Postgres => "SELECT operation_id,event_id,tenant_id,actor_id,client_id,replay_generation,recorded_at_ms FROM outbox_dlq_replay_audit WHERE operation_id = $1",
        DbBackend::Sqlite => "SELECT operation_id,event_id,tenant_id,actor_id,client_id,replay_generation,recorded_at_ms FROM outbox_dlq_replay_audit WHERE operation_id = ?1",
        _ => return Err(invalid()),
    };
    let id = &record.identity;
    let row = txn.query_one_raw(Statement::from_sql_and_values(
        backend, sql, [id.operation_id.to_string().into()],
    )).await?.ok_or_else(invalid)?;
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
