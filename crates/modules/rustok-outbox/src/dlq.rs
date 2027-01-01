//! Tenant-scoped Outbox operator reads and transactional replay commands.
//! The executable host supplies credential authority; Outbox alone owns the
//! failed-to-pending edge, receipt settlement and durable replay audit.

use chrono::{DateTime, Utc};
use rustok_api::{PortContext, PortError, PortErrorKind};
use rustok_outbox_ports::{
    DlqEvent, DlqFilter, DlqListRequest, DlqPage, DlqReplayAuthority, DlqReplayReceipt,
    DlqReplayRequest, OutboxDlqPort,
};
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

#[derive(Debug, sea_orm::FromQueryResult)]
struct DlqEventRow {
    tenant_id: Option<Uuid>,
    payload_tenant: Option<String>,
    id: Uuid,
    event_type: String,
    schema_version: i16,
    retry_count: i32,
    replay_generation: i64,
    last_error: Option<String>,
    created_at: DateTime<Utc>,
}

impl DlqEventRow {
    fn into_event(self) -> Result<DlqEvent, sea_orm::DbErr> {
        let tenant_id = self
            .tenant_id
            .or_else(|| {
                self.payload_tenant
                    .as_deref()
                    .and_then(|value| value.parse().ok())
            })
            .ok_or_else(|| {
                sea_orm::DbErr::Custom("DLQ row lacks effective tenant evidence".into())
            })?;
        Ok(DlqEvent {
            tenant_id,
            id: self.id,
            event_type: self.event_type,
            schema_version: self.schema_version,
            retry_count: self.retry_count,
            replay_generation: self.replay_generation,
            last_error: self.last_error,
            created_at: self.created_at,
        })
    }
}

async fn list_failed_events(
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
    let filter = filter.normalized();
    let limit = filter.limit;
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
            entity::Column::TenantId,
            entity::Column::EventType,
            entity::Column::SchemaVersion,
            entity::Column::RetryCount,
            entity::Column::LastError,
            entity::Column::CreatedAt,
        ])
        .column_as(Expr::cust("replay_generation"), "replay_generation")
        .column_as(
            Expr::cust(format!(
                "CASE WHEN tenant_id IS NULL THEN {} END",
                sys_event_payload_tenant_sql(db.get_database_backend())
            )),
            "payload_tenant",
        )
        .limit(limit)
        .into_model::<DlqEventRow>()
        .all(db)
        .await?;
    Ok(DlqPage {
        request: DlqListRequest { tenant_id, filter },
        total: usize::try_from(total).unwrap_or(usize::MAX),
        items: items
            .into_iter()
            .map(DlqEventRow::into_event)
            .collect::<Result<_, _>>()?,
    })
}

/// One host-selected owner bound to its admitted database. Read count and
/// rows use one snapshot, replay uses the existing durable receipt protocol.
pub struct NativeOutboxDlq {
    db: DatabaseConnection,
}

impl NativeOutboxDlq {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }
}

fn dlq_read_error(_: sea_orm::DbErr) -> PortError {
    PortError::unavailable(
        "outbox.dlq_read_unavailable",
        "DLQ listing is temporarily unavailable",
    )
}

fn deadline(context: &PortContext) -> Result<tokio::time::Instant, PortError> {
    tokio::time::Instant::now()
        .checked_add(std::time::Duration::from_millis(
            context.deadline_ms.unwrap_or_default(),
        ))
        .ok_or_else(|| {
            PortError::validation(
                "outbox.dlq_deadline_invalid",
                "DLQ deadline is outside supported range",
            )
        })
}

fn elapsed() -> PortError {
    PortError::timeout("outbox.dlq_deadline_exceeded", "DLQ deadline exceeded")
}

#[async_trait::async_trait]
impl OutboxDlqPort for NativeOutboxDlq {
    type Transaction = DatabaseTransaction;
    async fn list_failed_events(
        &self,
        context: PortContext,
        request: DlqListRequest,
    ) -> Result<DlqPage, PortError> {
        request.validate(&context)?;
        let deadline = deadline(&context)?;
        let read = async {
            let txn = match self.db.get_database_backend() {
                DbBackend::Postgres => {
                    self.db
                        .begin_with_config(
                            Some(sea_orm::IsolationLevel::RepeatableRead),
                            Some(sea_orm::AccessMode::ReadOnly),
                        )
                        .await
                }
                DbBackend::Sqlite => self.db.begin().await,
                _ => {
                    return Err(PortError::validation(
                        "outbox.dlq_backend_invalid",
                        "unsupported DLQ database",
                    ));
                }
            }
            .map_err(dlq_read_error)?;
            let result = list_failed_events(&txn, request.tenant_id, request.filter.clone())
                .await
                .map_err(dlq_read_error)
                .and_then(|page| {
                    page.validate(&request)?;
                    Ok(page)
                });
            match result {
                Ok(page) => {
                    txn.commit().await.map_err(dlq_read_error)?;
                    Ok(page)
                }
                Err(error) => {
                    txn.rollback().await.map_err(dlq_read_error)?;
                    Err(error)
                }
            }
        };
        tokio::time::timeout_at(deadline, read)
            .await
            .map_err(|_| elapsed())?
    }
    async fn replay_dlq(
        &self,
        context: PortContext,
        command: DlqReplayRequest,
        authority: &dyn DlqReplayAuthority<Transaction = DatabaseTransaction>,
    ) -> Result<DlqReplayReceipt, PortError> {
        command.validate(&context)?;
        let authority = DeadlineAuthority {
            authority,
            deadline: deadline(&context)?,
        };
        // Do not cancel an admitted mutation/settlement. Deadline checks
        // participate in the existing rollback and release protocol.
        replay_dlq(&self.db, command, &authority).await?;
        let receipt = DlqReplayReceipt {
            command,
            requeued_generation: command
                .generation
                .checked_add(1)
                .ok_or_else(generation_conflict)?,
        };
        receipt.validate(&command)?;
        Ok(receipt)
    }
}

struct DeadlineAuthority<'a> {
    authority: &'a dyn DlqReplayAuthority<Transaction = DatabaseTransaction>,
    deadline: tokio::time::Instant,
}

impl DeadlineAuthority<'_> {
    fn require_live(&self) -> Result<(), PortError> {
        if tokio::time::Instant::now() >= self.deadline {
            return Err(elapsed());
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl DlqReplayAuthority for DeadlineAuthority<'_> {
    type Transaction = DatabaseTransaction;
    async fn prepare(&self, command: &DlqReplayRequest) -> Result<(), PortError> {
        self.require_live()?;
        self.authority.prepare(command).await?;
        self.require_live()
    }
    async fn lock(&self, txn: &DatabaseTransaction) -> Result<DateTime<Utc>, PortError> {
        self.require_live()?;
        let deadline = self.authority.lock(txn).await?;
        self.require_live()?;
        Ok(deadline)
    }
    async fn check(
        &self,
        txn: &DatabaseTransaction,
        deadline: DateTime<Utc>,
    ) -> Result<(), PortError> {
        self.require_live()?;
        self.authority.check(txn, deadline).await?;
        self.require_live()
    }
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

// Credential/role fences precede receipt and event locks.
async fn replay_dlq(
    db: &DatabaseConnection,
    command: DlqReplayRequest,
    authority: &dyn DlqReplayAuthority<Transaction = DatabaseTransaction>,
) -> Result<(), PortError> {
    let DlqReplayRequest {
        tenant_id,
        actor_id,
        client_id,
        event_id: id,
        idempotency_key: key,
        generation,
    } = command;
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

fn sys_event_tenant_sql(backend: DbBackend) -> String {
    let parameter = if backend == DbBackend::Sqlite {
        "?"
    } else {
        "$1"
    };
    format!("({}) = {parameter}", sys_event_payload_tenant_sql(backend))
}

fn sys_event_payload_tenant_sql(backend: DbBackend) -> &'static str {
    // Prefer the canonical JSON tenant even if its value is null or invalid.
    // Only a missing canonical key permits the nested fallback. The indexed
    // tenant column remains authoritative; the same expression proves rows.
    match backend {
        DbBackend::Sqlite => {
            "CASE WHEN json_type(payload, '$.tenant_id') IS NOT NULL THEN json_extract(payload, '$.tenant_id') ELSE json_extract(payload, '$.event.tenant_id') END"
        }
        _ => {
            "CASE WHEN payload->'tenant_id' IS NOT NULL THEN payload->>'tenant_id' ELSE payload->'event'->>'tenant_id' END"
        }
    }
}

#[cfg(test)]
mod tests;
