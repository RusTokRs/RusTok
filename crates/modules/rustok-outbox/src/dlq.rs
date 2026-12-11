//! Tenant-scoped Outbox operator reads and transactional replay commands.
//! The executable host supplies credential authority; Outbox alone owns the
//! failed-to-pending edge, receipt settlement and durable replay audit.

use chrono::{DateTime, Utc};
use rustok_api::{PortError, PortErrorKind};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend,
    EntityTrait, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect, Statement, TransactionTrait,
    sea_query::{Expr, LockBehavior, LockType},
};
use uuid::Uuid;

use crate::{
    entity::{self, SysEventStatus},
    idempotency::{self, Admission, OwnerOperationScope},
    replay_audit,
};

/// Tenant scope comes from the authenticated host, not the filter.
#[derive(Debug, Clone)]
pub struct DlqFilter {
    pub event_type: Option<String>,
    pub created_after: Option<DateTime<Utc>>,
    pub limit: u64,
}

#[derive(Debug, Clone, serde::Serialize, sea_orm::FromQueryResult)]
pub struct DlqEvent {
    pub id: Uuid,
    pub event_type: String,
    pub schema_version: i16,
    pub retry_count: i32,
    pub replay_generation: i64,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug)]
pub struct DlqPage {
    pub total: usize,
    pub items: Vec<DlqEvent>,
}

pub async fn list_failed_events(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    filter: DlqFilter,
) -> Result<DlqPage, sea_orm::DbErr> {
    if tenant_id.is_nil()
        || !matches!(
            db.get_database_backend(),
            DbBackend::Postgres | DbBackend::Sqlite
        )
    {
        return Err(sea_orm::DbErr::Custom(
            "invalid DLQ tenant scope or database backend".into(),
        ));
    }
    let limit = filter.limit.clamp(1, 200);
    let mut db_query = entity::Entity::find()
        .filter(entity::Column::Status.eq(SysEventStatus::Failed))
        .filter(sys_event_tenant_condition(
            db.get_database_backend(),
            tenant_id,
        ))
        .order_by_desc(entity::Column::CreatedAt)
        .order_by_desc(entity::Column::Id);

    if let Some(event_type) = filter
        .event_type
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        db_query = db_query.filter(entity::Column::EventType.eq(event_type));
    }

    if let Some(created_after) = filter.created_after {
        db_query = db_query.filter(entity::Column::CreatedAt.gte(created_after));
    }

    // `total` is the number of matching DLQ events, not the number of
    // rows returned in the limited page.
    let total = db_query.clone().count(db).await?;
    // Read the cycle token in the same statement as the listed event.
    let items = db_query
        .select_only()
        .columns([
            entity::Column::Id,
            entity::Column::EventType,
            entity::Column::SchemaVersion,
            entity::Column::RetryCount,
            entity::Column::LastError,
            entity::Column::CreatedAt,
        ])
        .column_as(Expr::cust("replay_generation"), "replay_generation")
        .limit(limit)
        .into_model::<DlqEvent>()
        .all(db)
        .await?;
    Ok(DlqPage {
        total: usize::try_from(total).unwrap_or(usize::MAX),
        items,
    })
}

fn unavailable() -> PortError {
    PortError::unavailable(
        "outbox.dlq_replay_unavailable",
        "DLQ replay is temporarily unavailable",
    )
}

fn generation_conflict() -> PortError {
    PortError::conflict(
        "outbox.dlq_replay_generation_conflict",
        "DLQ generation changed; refresh the listing before issuing a new command",
    )
}

fn not_failed() -> PortError {
    PortError::validation(
        "outbox.dlq_replay_not_failed",
        "Only failed (DLQ) events without unresolved attempts can be replayed",
    )
}

#[derive(sea_orm::FromQueryResult)]
struct ReplayGeneration {
    replay_generation: i64,
}

#[derive(Debug, Clone, Copy)]
pub struct DlqReplayRequest {
    pub tenant_id: Uuid,
    pub actor_id: Uuid,
    pub client_id: Option<Uuid>,
    pub event_id: Uuid,
    pub idempotency_key: Uuid,
    pub generation: i64,
}

/// Trusted host authority seam, not a user-provided authorization decision.
/// Prepare binds the exact command identity to a live credential.
/// Lock the host's credential/role fences before the receipt/source locks;
/// check revalidates the admitted deadline before every terminal settlement,
/// including retained success or refusal. Neither callback may commit.
#[async_trait::async_trait]
pub trait DlqReplayAuthority: Send + Sync {
    async fn prepare(&self, command: &DlqReplayRequest) -> Result<(), PortError>;
    async fn lock(&self, txn: &DatabaseTransaction) -> Result<DateTime<Utc>, PortError>;
    async fn check(
        &self,
        txn: &DatabaseTransaction,
        deadline: DateTime<Utc>,
    ) -> Result<(), PortError>;
}

// Credential/role fences precede receipt and event locks.
pub async fn replay_dlq(
    db: &DatabaseConnection,
    command: DlqReplayRequest,
    authority: &impl DlqReplayAuthority,
) -> Result<(), PortError> {
    let DlqReplayRequest {
        tenant_id,
        actor_id,
        client_id,
        event_id: id,
        idempotency_key: key,
        generation,
    } = command;
    if generation < 0 {
        return Err(PortError::validation(
            "outbox.dlq_replay_generation_invalid",
            "Replay generation must be nonnegative",
        ));
    }
    if tenant_id.is_nil()
        || actor_id.is_nil()
        || id.is_nil()
        || key.is_nil()
        || client_id.is_some_and(|id| id.is_nil())
    {
        return Err(PortError::validation(
            "outbox.dlq_replay_identity_invalid",
            "DLQ replay identities must not be nil",
        ));
    }
    let receipt_key = idempotency::scoped_caller_idempotency_key(
        "outbox",
        tenant_id,
        actor_id,
        "dlq-replay",
        None,
        &key.to_string(),
    );
    // Bind the key to the event and OAuth client; a changed subject is a
    // conflict, not a second command under the same actor's key.
    let request = replay_audit::request(id, actor_id, client_id, generation);
    let response = serde_json::json!({"id": id, "status": "requeued"});
    authority.prepare(&command).await?;
    // Receipt admission owns a separate short transaction. Do not retain
    // earlier SQL locks across this independent pool checkout.
    let admission = idempotency::admit(
        db,
        OwnerOperationScope::Tenant(tenant_id),
        "outbox",
        &receipt_key,
        "dlq-replay",
        &request,
    )
    .await;
    let txn = match db.begin().await {
        Ok(txn) => txn,
        Err(_) => {
            // No mutation transaction was opened; release a fresh receipt.
            let error = unavailable();
            if let Ok(Admission::Run(lease)) = admission {
                idempotency::release_retryable(db, lease, &error).await?;
            }
            return Err(error);
        }
    };
    let deadline = match authority.lock(&txn).await {
        Ok(deadline) => deadline,
        Err(error) => {
            txn.rollback().await.map_err(|_| unavailable())?;
            if let Ok(Admission::Run(lease)) = admission {
                idempotency::release_retryable(db, lease, &unavailable()).await?;
            }
            return Err(error);
        }
    };
    let lease = match admission {
        Ok(Admission::Run(lease)) => lease,
        outcome => {
            let verification = async {
                if matches!(&outcome, Ok(Admission::Replay(stored)) if *stored == response) {
                    replay_audit::verify_retained_success(
                        &txn,
                        &receipt_key,
                        tenant_id,
                        actor_id,
                        client_id,
                        id,
                        generation,
                    )
                    .await
                    .map_err(|_| unavailable())?;
                }
                authority.check(&txn, deadline).await
            }
            .await;
            if let Err(error) = verification {
                txn.rollback().await.map_err(|_| unavailable())?;
                return Err(error);
            }
            txn.commit().await.map_err(|_| unavailable())?;
            return match outcome {
                Ok(Admission::Replay(stored)) if stored == response => Ok(()),
                Ok(Admission::Replay(_)) => Err(PortError::invariant_violation(
                    "outbox.dlq_replay_receipt_invalid",
                    "Unexpected stored DLQ replay response",
                )),
                Ok(Admission::ReplayError(error)) | Err(error) => Err(error),
                Ok(Admission::Run(_)) => unreachable!("run admission handled above"),
            };
        }
    };
    if let Err(error) = idempotency::lock_current(&txn, lease).await {
        // The lease may already belong to a newer admission. Never release
        // an unproven lease.
        txn.rollback().await.map_err(|_| unavailable())?;
        return Err(error);
    }
    match requeue_failed_event(&txn, tenant_id, id, generation).await {
        Ok((expected, history)) => {
            // Audit, source transition and receipt settle in one outer transaction.
            let settlement: std::result::Result<(), PortError> = async {
                let audit = replay_audit::append(
                    &txn,
                    lease,
                    replay_audit::ReplayAuditIdentity {
                        operation_id: lease.operation_id,
                        tenant_id,
                        actor_id,
                        client_id,
                        event_id: id,
                        generation,
                    },
                )
                .await
                .map_err(|_| unavailable())?;
                idempotency::complete(&txn, lease, &response).await?;
                replay_audit::verify(&txn, &audit)
                    .await
                    .map_err(|_| unavailable())?;
                history.verify(&txn, id).await.map_err(|_| unavailable())?;
                let saved = entity::Entity::find()
                    .filter(entity::Column::Id.eq(id))
                    .filter(sys_event_tenant_condition(
                        txn.get_database_backend(),
                        tenant_id,
                    ))
                    .one(&txn)
                    .await
                    .map_err(|_| unavailable())?;
                let saved_generation = entity::Entity::find()
                    .filter(entity::Column::Id.eq(id))
                    .filter(sys_event_tenant_condition(
                        txn.get_database_backend(),
                        tenant_id,
                    ))
                    .select_only()
                    .column_as(Expr::cust("replay_generation"), "replay_generation")
                    .into_model::<ReplayGeneration>()
                    .one(&txn)
                    .await
                    .map_err(|_| unavailable())?;
                if saved.as_ref() != Some(&expected)
                    || saved_generation.map(|row| row.replay_generation)
                        != generation.checked_add(1)
                {
                    return Err(unavailable());
                }
                Ok(())
            }
            .await;
            if settlement.is_err() {
                txn.rollback().await.map_err(|_| unavailable())?;
                let error = unavailable();
                idempotency::release_retryable(db, lease, &error).await?;
                return Err(error);
            }
            if let Err(error) = authority.check(&txn, deadline).await {
                txn.rollback().await.map_err(|_| unavailable())?;
                idempotency::release_retryable(db, lease, &unavailable()).await?;
                return Err(error);
            }
            txn.commit().await.map_err(|_| unavailable())?;
            tracing::info!(tenant_id = %tenant_id, event_id = %id, actor_id = %actor_id,
                operation_id = %lease.operation_id, "DLQ replay committed");
            Ok(())
        }
        Err(terminal)
            if matches!(
                terminal.kind,
                PortErrorKind::NotFound | PortErrorKind::Validation | PortErrorKind::Conflict
            ) =>
        {
            // The nested requeue transaction has rolled back. Record the
            // terminal refusal before releasing the receipt lock.
            let settlement = async {
                idempotency::fail(&txn, lease, &terminal).await?;
                authority.check(&txn, deadline).await
            }
            .await;
            if let Err(error) = settlement {
                txn.rollback().await.map_err(|_| unavailable())?;
                idempotency::release_retryable(db, lease, &unavailable()).await?;
                return Err(error);
            }
            txn.commit().await.map_err(|_| unavailable())?;
            Err(terminal)
        }
        Err(_) => {
            // Release only after confirmed rollback; ambiguous commit is
            // resolved by a later receipt admission.
            txn.rollback().await.map_err(|_| unavailable())?;
            let error = unavailable();
            idempotency::release_retryable(db, lease, &error).await?;
            Err(error)
        }
    }
}

async fn requeue_failed_event(
    db: &(impl ConnectionTrait + TransactionTrait<Transaction = sea_orm::DatabaseTransaction>),
    tenant_id: Uuid,
    id: Uuid,
    generation: i64,
) -> Result<(entity::Model, replay_audit::ReplayHistorySnapshot), PortError> {
    let next_generation = generation
        .checked_add(1)
        .filter(|_| generation >= 0)
        .ok_or_else(generation_conflict)?;
    // Own the transaction even for plain-connection callers.
    let txn = db.begin().await.map_err(|_| unavailable())?;
    let backend = txn.get_database_backend();
    match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared("LOCK TABLE sys_events IN ROW EXCLUSIVE MODE NOWAIT")
                .await
                .map_err(|_| unavailable())?;
        }
        DbBackend::Sqlite => {
            txn.execute_unprepared("UPDATE sys_events SET retry_count = retry_count WHERE 1 = 0")
                .await
                .map_err(|_| unavailable())?;
        }
        _ => return Err(unavailable()),
    }
    let scoped = || {
        entity::Entity::find()
            .filter(entity::Column::Id.eq(id))
            .filter(sys_event_tenant_condition(backend, tenant_id))
    };
    let model = if backend == DbBackend::Postgres {
        scoped()
            .lock_with_behavior(LockType::Update, LockBehavior::Nowait)
            .one(&txn)
            .await
    } else {
        scoped().one(&txn).await
    }
    .map_err(|_| unavailable())?;
    let Some(model) = model else {
        txn.rollback().await.map_err(|_| unavailable())?;
        return Err(PortError::not_found(
            "outbox.dlq_replay_not_found",
            "Not found",
        ));
    };

    let generation_row = scoped()
        .select_only()
        .column_as(Expr::cust("replay_generation"), "replay_generation")
        .into_model::<ReplayGeneration>()
        .one(&txn)
        .await
        .map_err(|_| unavailable())?;
    if generation_row.map(|row| row.replay_generation) != Some(generation) {
        txn.rollback().await.map_err(|_| unavailable())?;
        return Err(generation_conflict());
    }

    if model.status != SysEventStatus::Failed
        || model.claimed_by.is_some()
        || model.claimed_at.is_some()
    {
        txn.rollback().await.map_err(|_| unavailable())?;
        return Err(not_failed());
    }
    if backend == DbBackend::Postgres {
        // The state guard and explicit predicate read attempt history.
        txn.execute_unprepared("LOCK TABLE outbox_dispatch_attempts IN ACCESS SHARE MODE NOWAIT")
            .await
            .map_err(|_| unavailable())?;
    }

    // Classify a business refusal using locked source/history evidence,
    // not the affected-row count of a write that a trigger may suppress.
    // Canonical attempt mutations require the source lock.
    if scoped()
        .filter(Expr::cust("EXISTS (SELECT 1 FROM outbox_dispatch_attempts WHERE event_id = sys_events.id AND state = 'open')"))
        .one(&txn).await.map_err(|_| unavailable())?.is_some()
    {
        txn.rollback().await.map_err(|_| unavailable())?;
        return Err(not_failed());
    }

    let history = replay_audit::ReplayHistorySnapshot::capture(&txn, id)
        .await
        .map_err(|_| unavailable())?;

    // The generation column belongs only to replay admission, not ordinary
    // event writers. Update it in the same SQL statement as the state edge.
    let sql = match backend {
        DbBackend::Postgres => {
            "UPDATE sys_events SET status = 'pending', retry_count = 0, next_attempt_at = NULL, last_error = NULL, claimed_by = NULL, claimed_at = NULL, dispatched_at = NULL, replay_generation = replay_generation + 1 WHERE id = $1 AND (tenant_id = $2 OR (tenant_id IS NULL AND (CASE WHEN payload->'tenant_id' IS NOT NULL THEN payload->>'tenant_id' ELSE payload->'event'->>'tenant_id' END) = $3)) AND replay_generation = $4 AND status = 'failed' AND claimed_by IS NULL AND claimed_at IS NULL AND NOT EXISTS (SELECT 1 FROM outbox_dispatch_attempts WHERE event_id = sys_events.id AND state = 'open')"
        }
        DbBackend::Sqlite => {
            "UPDATE sys_events SET status = 'pending', retry_count = 0, next_attempt_at = NULL, last_error = NULL, claimed_by = NULL, claimed_at = NULL, dispatched_at = NULL, replay_generation = replay_generation + 1 WHERE id = ?1 AND (tenant_id = ?2 OR (tenant_id IS NULL AND (CASE WHEN json_type(payload, '$.tenant_id') IS NOT NULL THEN json_extract(payload, '$.tenant_id') ELSE json_extract(payload, '$.event.tenant_id') END) = ?3)) AND replay_generation = ?4 AND status = 'failed' AND claimed_by IS NULL AND claimed_at IS NULL AND NOT EXISTS (SELECT 1 FROM outbox_dispatch_attempts WHERE event_id = sys_events.id AND state = 'open')"
        }
        _ => return Err(unavailable()),
    };
    let result = txn
        .execute_raw(Statement::from_sql_and_values(
            backend,
            sql,
            [
                id.into(),
                tenant_id.into(),
                tenant_id.to_string().into(),
                generation.into(),
            ],
        ))
        .await
        .map_err(|_| unavailable())?;

    if result.rows_affected() != 1 {
        // Eligibility was established under the source lock. A suppressed
        // or otherwise unexpected write is a retryable persistence failure,
        // never a terminal command refusal cached under the idempotency key.
        txn.rollback().await.map_err(|_| unavailable())?;
        return Err(unavailable());
    }

    let mut expected = model;
    expected.status = SysEventStatus::Pending;
    expected.retry_count = 0;
    expected.next_attempt_at = None;
    expected.last_error = None;
    expected.claimed_by = None;
    expected.claimed_at = None;
    expected.dispatched_at = None;
    let saved = scoped().one(&txn).await.map_err(|_| unavailable())?;
    let saved_generation = scoped()
        .select_only()
        .column_as(Expr::cust("replay_generation"), "replay_generation")
        .into_model::<ReplayGeneration>()
        .one(&txn)
        .await
        .map_err(|_| unavailable())?;
    if saved.as_ref() != Some(&expected)
        || saved_generation.map(|row| row.replay_generation) != Some(next_generation)
    {
        txn.rollback().await.map_err(|_| unavailable())?;
        return Err(unavailable());
    }
    history.verify(&txn, id).await.map_err(|_| unavailable())?;
    txn.commit().await.map_err(|_| unavailable())?;
    Ok((expected, history))
}

fn sys_event_tenant_condition(backend: DbBackend, tenant_id: Uuid) -> Condition {
    // Keep the indexed UUID comparison typed independently of the legacy
    // JSON text comparison. PostgreSQL cannot use one bind parameter as
    // both UUID and text, and SQLite custom expressions need a plain '?'.
    Condition::any()
        .add(entity::Column::TenantId.eq(tenant_id))
        .add(
            Condition::all()
                .add(entity::Column::TenantId.is_null())
                .add(Expr::cust_with_values(
                    sys_event_tenant_sql(backend),
                    [tenant_id.to_string()],
                )),
        )
}

fn sys_event_tenant_sql(backend: DbBackend) -> &'static str {
    // The indexed tenant column is authoritative. For an unbackfilled row
    // prefer the canonical JSON tenant, even if its value is null or invalid.
    // Only a missing canonical key permits the nested legacy fallback.
    match backend {
        DbBackend::Sqlite => {
            "(CASE WHEN json_type(payload, '$.tenant_id') IS NOT NULL THEN json_extract(payload, '$.tenant_id') ELSE json_extract(payload, '$.event.tenant_id') END) = ?"
        }
        _ => {
            "(CASE WHEN payload->'tenant_id' IS NOT NULL THEN payload->>'tenant_id' ELSE payload->'event'->>'tenant_id' END) = $1"
        }
    }
}

#[cfg(test)]
mod tests;
