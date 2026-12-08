use crate::error::{Error, Result, http_error};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::HeaderMap,
};
use chrono::{DateTime, Utc};
use rustok_api::{Action, Permission, PortError, Resource, has_effective_permission};
use rustok_core::events::{ReliabilityLevel, TransactionalEventBus};
use rustok_outbox::{
    entity::{self, SysEventStatus},
    idempotency::{self, Admission, OwnerOperationScope},
    replay_audit,
};
use rustok_telemetry::metrics;
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait,
    PaginatorTrait, QueryFilter, QueryOrder, QuerySelect, Statement, TransactionTrait,
    sea_query::{Expr, LockBehavior, LockType},
};
use serde::{Deserialize, Serialize};
use std::time::Instant;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::extractors::{auth::CurrentUser, rbac::RequireLogsRead, tenant::CurrentTenant};
use crate::services::{
    auth_admin_mutation_provider::ServerAuthAdminMutationProvider,
    rbac_request_scope::{bind_admin_context, credential_for_admin},
    server_runtime_context::{ServerAuthRuntime, ServerRuntimeContext},
};
use rustok_auth::{AuthAdminMutationContext, AuthAdminMutationError};
use sea_orm::DatabaseTransaction;

#[derive(Debug, Deserialize)]
pub struct DlqQuery {
    pub event_type: Option<String>,
    pub created_after: Option<DateTime<Utc>>,
    #[serde(default = "default_limit")]
    pub limit: u64,
}

#[derive(Debug, Serialize, ToSchema, sea_orm::FromQueryResult)]
pub struct DlqEventItem {
    pub id: Uuid,
    pub event_type: String,
    pub schema_version: i16,
    pub retry_count: i32,
    pub replay_generation: i64,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DlqListResponse {
    pub total: usize,
    pub items: Vec<DlqEventItem>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DlqReplayResponse {
    pub id: Uuid,
    pub status: &'static str,
}

#[utoipa::path(
    get,
    path = "/api/admin/events/dlq",
    params(
        ("event_type" = Option<String>, Query, description = "Filter by event type"),
        ("created_after" = Option<DateTime<Utc>>, Query, description = "Filter by events created after timestamp (RFC 3339)"),
        ("limit" = Option<u64>, Query, description = "Maximum number of results (1-200)"),
    ),
    responses(
        (status = 200, description = "Tenant-scoped DLQ event list", body = DlqListResponse),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Events is not using Outbox"),
    ),
    security(("bearer_auth" = [])),
    tag = "admin"
)]
pub async fn list_dlq(
    State(ctx): State<ServerRuntimeContext>,
    CurrentTenant(tenant): CurrentTenant,
    _user: RequireLogsRead,
    Query(query): Query<DlqQuery>,
) -> Result<Json<DlqListResponse>> {
    tracing::debug!(
        tenant_id = %tenant.id,
        event_type_len = query.event_type.as_deref().map(str::len),
        limit = query.limit,
        "Handling list DLQ events request"
    );

    require_outbox_delivery(&ctx)?;

    let requested_limit = Some(query.limit);
    let limit = query.limit.clamp(1, 200);

    let mut db_query = entity::Entity::find()
        .filter(entity::Column::Status.eq(SysEventStatus::Failed))
        .filter(sys_event_tenant_condition(
            ctx.db().get_database_backend(),
            tenant.id,
        ))
        .order_by_desc(entity::Column::CreatedAt)
        .order_by_desc(entity::Column::Id);

    if let Some(event_type) = query
        .event_type
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        db_query = db_query.filter(entity::Column::EventType.eq(event_type));
    }

    if let Some(created_after) = query.created_after {
        db_query = db_query.filter(entity::Column::CreatedAt.gte(created_after));
    }

    let query_started_at = Instant::now();
    // `total` is the number of matching DLQ events, not the number of
    // rows returned in the limited page.
    let total = db_query
        .clone()
        .count(ctx.db())
        .await
        .map_err(Error::Database)?;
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
        .into_model::<DlqEventItem>()
        .all(ctx.db())
        .await
        .map_err(Error::Database)?;
    metrics::record_read_path_query(
        "http",
        "admin.list_dlq",
        "dlq_page",
        query_started_at.elapsed().as_secs_f64(),
        items.len() as u64,
    );

    metrics::record_read_path_budget(
        "http",
        "admin.list_dlq",
        requested_limit,
        limit,
        items.len(),
    );

    Ok(Json(DlqListResponse {
        total: usize::try_from(total).unwrap_or(usize::MAX),
        items,
    }))
}

#[derive(Debug, Deserialize)]
pub struct DlqReplayQuery {
    pub replay_generation: i64,
}

#[derive(sea_orm::FromQueryResult)]
struct ReplayGeneration {
    replay_generation: i64,
}

#[utoipa::path(
    post,
    path = "/api/admin/events/dlq/{id}/replay",
    params(
        ("id" = Uuid, Path, description = "Tenant-owned DLQ event UUID to replay"),
        ("Idempotency-Key" = Uuid, Header, description = "Required non-nil UUID; reuse for retries of the same operator command"),
        ("replay_generation" = i64, Query, description = "Required generation from the DLQ listing"),
    ),
    responses(
        (status = 200, description = "Event requeued for processing", body = DlqReplayResponse),
        (status = 400, description = "Event is not in failed status"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "logs:manage required"),
        (status = 404, description = "Tenant-owned event not found or Events is not using Outbox"),
        (status = 409, description = "Stale replay generation or conflicting idempotency key"),
        (status = 503, description = "Replay admission or settlement is temporarily unavailable"),
    ),
    security(("bearer_auth" = [])),
    tag = "admin"
)]
pub async fn replay_dlq_event(
    State(auth_runtime): State<ServerAuthRuntime>,
    CurrentTenant(tenant): CurrentTenant,
    user: CurrentUser,
    Path(id): Path<Uuid>,
    Query(query): Query<DlqReplayQuery>,
    headers: HeaderMap,
) -> Result<Json<DlqReplayResponse>> {
    tracing::debug!(
        tenant_id = %tenant.id,
        event_id = %id,
        "Handling replay DLQ event request"
    );

    let required_permission = Permission::new(Resource::Logs, Action::Manage);
    if !has_effective_permission(&user.permissions, &required_permission) {
        return Err(forbidden_error("Permission denied: logs:manage required"));
    }

    let ctx = auth_runtime.runtime_ctx();
    require_outbox_delivery(ctx)?;
    let key = crate::common::idempotency::optional_uuid_header(&headers)?
        .ok_or_else(|| Error::BadRequest("Idempotency-Key header is required".into()))?;
    let config = auth_runtime.require_auth_config()?.clone();
    let context = bind_admin_context(tenant.id, user.user.id, user.principal_kind, None)
        .map_err(|error| http_error(rustok_web::port_error_to_http_error(operator_error(error))))?;
    let evidence = credential_for_admin(&context)
        .map_err(|error| http_error(rustok_web::port_error_to_http_error(operator_error(error))))?
        .ok_or_else(|| forbidden_error("Live operator credential required"))?;
    if evidence.session_id != user.session_id
        || evidence.oauth.as_ref().map(|oauth| oauth.client_id) != user.client_id
    {
        return Err(forbidden_error("Operator credential binding changed"));
    }
    let provider = ServerAuthAdminMutationProvider::new(ctx, config);
    let authority = ReplayAuthority::Live {
        provider: &provider,
        context: &context,
    };
    replay_with_authority(
        ctx.db(),
        tenant.id,
        user.user.id,
        user.client_id,
        id,
        key,
        query.replay_generation,
        authority,
    )
    .await
    .map_err(|error| http_error(rustok_web::port_error_to_http_error(error)))?;

    Ok(Json(DlqReplayResponse {
        id,
        status: "requeued",
    }))
}

fn operator_error(error: AuthAdminMutationError) -> PortError {
    match error {
        AuthAdminMutationError::Unauthorized
        | AuthAdminMutationError::Forbidden(_)
        | AuthAdminMutationError::NotFound(_) => PortError::forbidden(
            "outbox.dlq_operator_denied",
            "Current logs:manage authority required",
        ),
        _ => PortError::unavailable(
            "outbox.dlq_authority_unavailable",
            "DLQ operator authority temporarily unavailable",
        ),
    }
}

enum ReplayAuthority<'a> {
    Live {
        provider: &'a ServerAuthAdminMutationProvider,
        context: &'a AuthAdminMutationContext,
    },
    #[cfg(test)]
    Fixture { deny_commit: bool },
}

impl ReplayAuthority<'_> {
    async fn prepare(&self) -> std::result::Result<(), PortError> {
        match self {
            Self::Live { provider, .. } => provider
                .prepare_operator_authority()
                .await
                .map_err(operator_error),
            #[cfg(test)]
            Self::Fixture { .. } => Ok(()),
        }
    }

    async fn lock(
        &self,
        txn: &DatabaseTransaction,
    ) -> std::result::Result<Option<DateTime<Utc>>, PortError> {
        match self {
            Self::Live { provider, context } => provider
                .lock_operator_authority(
                    txn,
                    context,
                    &Permission::new(Resource::Logs, Action::Manage),
                )
                .await
                .map(Some)
                .map_err(operator_error),
            #[cfg(test)]
            Self::Fixture { .. } => Ok(None),
        }
    }

    async fn check(
        &self,
        txn: &DatabaseTransaction,
        deadline: Option<DateTime<Utc>>,
    ) -> std::result::Result<(), PortError> {
        match self {
            Self::Live { provider, context } => provider
                .ensure_operator_authority(
                    txn,
                    context,
                    &Permission::new(Resource::Logs, Action::Manage),
                    deadline.ok_or_else(|| operator_error(AuthAdminMutationError::Unauthorized))?,
                )
                .await
                .map_err(operator_error),
            #[cfg(test)]
            Self::Fixture { deny_commit } if *deny_commit => {
                Err(operator_error(AuthAdminMutationError::Unauthorized))
            }
            #[cfg(test)]
            Self::Fixture { .. } => Ok(()),
        }
    }
}

// Storage-only fixtures cannot provide authenticated request evidence.
#[cfg(test)]
async fn replay_with_receipt(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    actor_id: Uuid,
    client_id: Option<Uuid>,
    id: Uuid,
    key: Uuid,
    generation: i64,
) -> std::result::Result<(), PortError> {
    replay_with_authority(
        db,
        tenant_id,
        actor_id,
        client_id,
        id,
        key,
        generation,
        ReplayAuthority::Fixture { deny_commit: false },
    )
    .await
}

// Credential/role fences precede receipt and event locks.
async fn replay_with_authority(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    actor_id: Uuid,
    client_id: Option<Uuid>,
    id: Uuid,
    key: Uuid,
    generation: i64,
    authority: ReplayAuthority<'_>,
) -> std::result::Result<(), PortError> {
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
    authority.prepare().await?;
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
    let unavailable = || {
        PortError::unavailable(
            "outbox.dlq_replay_unavailable",
            "DLQ replay is temporarily unavailable",
        )
    };
    let txn = db.begin().await.map_err(|_| unavailable())?;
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
            authority.check(&txn, deadline).await?;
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
    idempotency::lock_current(&txn, lease).await?;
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
        Err(error @ (Error::NotFound | Error::BadRequest(_) | Error::Conflict(_))) => {
            // The nested requeue transaction has rolled back. Record the
            // terminal refusal before releasing the receipt lock.
            let terminal = match error {
                Error::NotFound => PortError::not_found("outbox.dlq_replay_not_found", "Not found"),
                Error::Conflict(_) => PortError::conflict(
                    "outbox.dlq_replay_generation_conflict",
                    "DLQ generation changed; refresh the listing before issuing a new command",
                ),
                _ => PortError::validation(
                    "outbox.dlq_replay_not_failed",
                    "Only failed (DLQ) events without unresolved attempts can be replayed",
                ),
            };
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
) -> Result<(entity::Model, replay_audit::ReplayHistorySnapshot)> {
    let next_generation = generation
        .checked_add(1)
        .filter(|_| generation >= 0)
        .ok_or_else(|| Error::Conflict("DLQ replay generation exhausted or invalid".into()))?;
    // Own the transaction even for plain-connection callers.
    let txn = db.begin().await.map_err(Error::Database)?;
    let backend = txn.get_database_backend();
    match backend {
        DbBackend::Postgres => {
            txn.execute_unprepared("LOCK TABLE sys_events IN ROW EXCLUSIVE MODE NOWAIT")
                .await
                .map_err(Error::Database)?;
        }
        DbBackend::Sqlite => {
            txn.execute_unprepared("UPDATE sys_events SET retry_count = retry_count WHERE 1 = 0")
                .await
                .map_err(Error::Database)?;
        }
        _ => return Err(Error::InternalServerError),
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
    .map_err(Error::Database)?;
    let Some(model) = model else {
        txn.rollback().await.map_err(Error::Database)?;
        return Err(Error::NotFound);
    };

    let generation_row = scoped()
        .select_only()
        .column_as(Expr::cust("replay_generation"), "replay_generation")
        .into_model::<ReplayGeneration>()
        .one(&txn)
        .await
        .map_err(Error::Database)?;
    if generation_row.map(|row| row.replay_generation) != Some(generation) {
        txn.rollback().await.map_err(Error::Database)?;
        return Err(Error::Conflict("DLQ replay generation changed".into()));
    }

    if model.status != SysEventStatus::Failed
        || model.claimed_by.is_some()
        || model.claimed_at.is_some()
    {
        txn.rollback().await.map_err(Error::Database)?;
        return Err(Error::BadRequest(
            "Only failed (DLQ) events can be replayed".to_string(),
        ));
    }
    if backend == DbBackend::Postgres {
        // The state guard and explicit predicate read attempt history.
        txn.execute_unprepared("LOCK TABLE outbox_dispatch_attempts IN ACCESS SHARE MODE NOWAIT")
            .await
            .map_err(Error::Database)?;
    }

    // Classify a business refusal using locked source/history evidence,
    // not the affected-row count of a write that a trigger may suppress.
    // Canonical attempt mutations require the source lock.
    if scoped()
        .filter(Expr::cust("EXISTS (SELECT 1 FROM outbox_dispatch_attempts WHERE event_id = sys_events.id AND state = 'open')"))
        .one(&txn).await.map_err(Error::Database)?.is_some()
    {
        txn.rollback().await.map_err(Error::Database)?;
        return Err(Error::BadRequest(
            "Only failed (DLQ) events without unresolved attempts can be replayed".to_string(),
        ));
    }

    let history = replay_audit::ReplayHistorySnapshot::capture(&txn, id)
        .await
        .map_err(Error::Database)?;

    // The generation column belongs only to replay admission, not ordinary
    // event writers. Update it in the same SQL statement as the state edge.
    let sql = match backend {
        DbBackend::Postgres => {
            "UPDATE sys_events SET status = 'pending', retry_count = 0, next_attempt_at = NULL, last_error = NULL, claimed_by = NULL, claimed_at = NULL, dispatched_at = NULL, replay_generation = replay_generation + 1 WHERE id = $1 AND (tenant_id = $2 OR (tenant_id IS NULL AND (CASE WHEN payload->'tenant_id' IS NOT NULL THEN payload->>'tenant_id' ELSE payload->'event'->>'tenant_id' END) = $3)) AND replay_generation = $4 AND status = 'failed' AND claimed_by IS NULL AND claimed_at IS NULL AND NOT EXISTS (SELECT 1 FROM outbox_dispatch_attempts WHERE event_id = sys_events.id AND state = 'open')"
        }
        DbBackend::Sqlite => {
            "UPDATE sys_events SET status = 'pending', retry_count = 0, next_attempt_at = NULL, last_error = NULL, claimed_by = NULL, claimed_at = NULL, dispatched_at = NULL, replay_generation = replay_generation + 1 WHERE id = ?1 AND (tenant_id = ?2 OR (tenant_id IS NULL AND (CASE WHEN json_type(payload, '$.tenant_id') IS NOT NULL THEN json_extract(payload, '$.tenant_id') ELSE json_extract(payload, '$.event.tenant_id') END) = ?3)) AND replay_generation = ?4 AND status = 'failed' AND claimed_by IS NULL AND claimed_at IS NULL AND NOT EXISTS (SELECT 1 FROM outbox_dispatch_attempts WHERE event_id = sys_events.id AND state = 'open')"
        }
        _ => return Err(Error::InternalServerError),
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
        .map_err(Error::Database)?;

    if result.rows_affected() != 1 {
        // Eligibility was established under the source lock. A suppressed
        // or otherwise unexpected write is a retryable persistence failure,
        // never a terminal command refusal cached under the idempotency key.
        txn.rollback().await.map_err(Error::Database)?;
        return Err(Error::InternalServerError);
    }

    let mut expected = model;
    expected.status = SysEventStatus::Pending;
    expected.retry_count = 0;
    expected.next_attempt_at = None;
    expected.last_error = None;
    expected.claimed_by = None;
    expected.claimed_at = None;
    expected.dispatched_at = None;
    let saved = scoped().one(&txn).await.map_err(Error::Database)?;
    let saved_generation = scoped()
        .select_only()
        .column_as(Expr::cust("replay_generation"), "replay_generation")
        .into_model::<ReplayGeneration>()
        .one(&txn)
        .await
        .map_err(Error::Database)?;
    if saved.as_ref() != Some(&expected)
        || saved_generation.map(|row| row.replay_generation) != Some(next_generation)
    {
        txn.rollback().await.map_err(Error::Database)?;
        return Err(Error::InternalServerError);
    }
    history.verify(&txn, id).await.map_err(Error::Database)?;
    txn.commit().await.map_err(Error::Database)?;
    Ok((expected, history))
}

pub fn router() -> crate::routes::ServerRouter {
    axum::Router::new()
        .route("/api/admin/events/dlq", axum::routing::get(list_dlq))
        .route(
            "/api/admin/events/dlq/{id}/replay",
            axum::routing::post(replay_dlq_event),
        )
}

fn default_limit() -> u64 {
    100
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

fn require_outbox_delivery(ctx: &ServerRuntimeContext) -> Result<()> {
    let reliability = ctx
        .shared_get::<TransactionalEventBus>()
        .and_then(|writer| writer.reliability_level());
    if reliability == Some(ReliabilityLevel::Outbox) {
        return Ok(());
    }

    Err(http_error(rustok_web::HttpError::not_found(
        "outbox_inactive",
        "Events is not using Outbox",
    )))
}

fn forbidden_error(description: impl Into<String>) -> Error {
    http_error(rustok_web::HttpError::forbidden("forbidden", description))
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use rustok_api::{Action, Permission, Resource};
    use rustok_outbox::{
        OutboxRelay, OutboxTransport, SysEventsMigration,
        entity::{self, SysEventStatus},
    };
    use sea_orm::{ActiveModelTrait, Database, DatabaseConnection, DbBackend, EntityTrait, Set};
    use sea_orm_migration::{MigrationTrait, SchemaManager};
    use std::sync::Arc;
    use uuid::Uuid;

    use super::{Error, requeue_failed_event, sys_event_tenant_sql};

    #[test]
    fn dlq_requires_an_admitted_outbox_writer() {
        use axum::response::IntoResponse;
        use rustok_core::events::{MemoryTransport, TransactionalEventBus};

        let db = DatabaseConnection::default();
        let ctx = super::ServerRuntimeContext::new(db.clone(), Default::default());
        let status = || {
            super::require_outbox_delivery(&ctx)
                .unwrap_err()
                .into_response()
                .status()
        };
        assert_eq!(status(), axum::http::StatusCode::NOT_FOUND);

        ctx.shared_insert(TransactionalEventBus::read_only());
        assert_eq!(status(), axum::http::StatusCode::NOT_FOUND);

        ctx.shared_insert(TransactionalEventBus::new(Arc::new(
            MemoryTransport::with_capacity(8),
        )));
        assert_eq!(status(), axum::http::StatusCode::NOT_FOUND);

        ctx.shared_insert(TransactionalEventBus::new(Arc::new(OutboxTransport::new(
            db,
        ))));
        super::require_outbox_delivery(&ctx).unwrap();
    }

    async fn seed_failed_event(
        db: &DatabaseConnection,
        tenant_id: Option<Uuid>,
        event_type: &str,
        payload: serde_json::Value,
    ) -> Uuid {
        let id = Uuid::new_v4();
        let now = Utc::now() - chrono::Duration::seconds(3);
        entity::ActiveModel {
            id: Set(id),
            tenant_id: Set(tenant_id),
            event_type: Set(event_type.to_string()),
            schema_version: Set(1),
            payload: Set(payload),
            status: Set(SysEventStatus::Pending),
            retry_count: Set(0),
            next_attempt_at: Set(None),
            last_error: Set(None),
            claimed_by: Set(None),
            claimed_at: Set(None),
            created_at: Set(now),
            dispatched_at: Set(None),
        }
        .insert(db)
        .await
        .expect("insert canonical pending fixture");

        // An invalid envelope is rejected before transport I/O and follows
        // the real terminal-failure transition into the DLQ.
        let relay = OutboxRelay::new(db.clone(), Arc::new(OutboxTransport::new(db.clone())));
        assert_eq!(
            relay
                .process_pending_once(Some(1))
                .await
                .expect("relay invalid fixture"),
            1
        );
        let saved = entity::Entity::find_by_id(id)
            .one(db)
            .await
            .unwrap()
            .expect("failed event");
        assert_eq!(saved.status, SysEventStatus::Failed);
        assert_eq!(saved.retry_count, 1);
        id
    }

    #[test]
    fn dlq_replay_permission_is_manage_not_read() {
        assert_ne!(
            Permission::new(Resource::Logs, Action::Manage),
            Permission::LOGS_READ
        );
    }

    #[tokio::test]
    async fn replay_does_not_clobber_a_pending_event_claim() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("connect sqlite");
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .expect("create sys_events");
        rustok_outbox::RelayConfig::default()
            .verify_execution_admission(&db)
            .await
            .expect("bind execution policy");

        let event_id = Uuid::new_v4();
        let tenant_id = Uuid::new_v4();
        let now = Utc::now() - chrono::Duration::seconds(3);
        entity::ActiveModel {
            id: Set(event_id),
            tenant_id: Set(Some(tenant_id)),
            event_type: Set("sample.event".to_string()),
            schema_version: Set(1),
            payload: Set(serde_json::json!({"tenant_id": tenant_id})),
            status: Set(SysEventStatus::Pending),
            retry_count: Set(0),
            next_attempt_at: Set(None),
            last_error: Set(None),
            claimed_by: Set(None),
            claimed_at: Set(None),
            created_at: Set(now),
            dispatched_at: Set(None),
        }
        .insert(&db)
        .await
        .expect("insert canonical pending event");
        rustok_outbox::RelayConfig::default()
            .verify_execution_admission(&db)
            .await
            .expect("bind execution policy");
        let mut claimed: entity::ActiveModel = entity::Entity::find_by_id(event_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap()
            .into();
        claimed.claimed_by = Set(Some("worker-1".to_string()));
        claimed.claimed_at = Set(Some(now));
        claimed.update(&db).await.expect("claim pending event");

        assert!(
            requeue_failed_event(&db, tenant_id, event_id, 0)
                .await
                .is_err()
        );

        let stored = entity::Entity::find_by_id(event_id)
            .one(&db)
            .await
            .expect("load event")
            .expect("event should remain");
        assert_eq!(stored.status, SysEventStatus::Pending);
        assert_eq!(stored.retry_count, 0);
        assert_eq!(stored.claimed_by.as_deref(), Some("worker-1"));
        assert!(stored.claimed_at.is_some());
    }

    #[test]
    fn tenant_condition_covers_current_and_legacy_envelope_shapes() {
        for backend in [DbBackend::Postgres, DbBackend::Sqlite] {
            let sql = sys_event_tenant_sql(backend);
            assert!(sql.starts_with('('));
            assert!(sql.ends_with(if backend == DbBackend::Sqlite {
                " = ?"
            } else {
                " = $1"
            }));
            assert!(sql.contains("tenant_id"));
            assert!(sql.contains("event"));
        }
    }

    #[tokio::test]
    #[ignore = "requires a PostgreSQL connection via RUSTOK_MIGRATION_SMOKE_ADMIN_URL"]
    async fn postgres_dlq_scope_uses_independently_typed_binds_and_atomic_requeue() {
        use sea_orm::{
            ColumnTrait, ConnectionTrait, PaginatorTrait, QueryFilter, Statement, TransactionTrait,
        };

        let url = std::env::var("RUSTOK_MIGRATION_SMOKE_ADMIN_URL")
            .expect("isolated PostgreSQL test connection");
        rustok_test_utils::assert_postgres_url(&url);
        let db = Database::connect(&url).await.expect("connect PostgreSQL");
        let txn = db
            .begin()
            .await
            .expect("begin isolated fixture transaction");
        // The temporary table shadows any permanent sys_events table on this
        // connection. All reads and writes below use the same transaction.
        txn.execute_unprepared(
            "CREATE TEMP TABLE sys_events (id uuid PRIMARY KEY, tenant_id uuid, \
             event_type varchar(255) NOT NULL, schema_version smallint NOT NULL, \
             payload jsonb NOT NULL, status varchar(32) NOT NULL, retry_count integer NOT NULL, replay_generation bigint NOT NULL DEFAULT 0, \
             next_attempt_at timestamptz, last_error varchar(2048), claimed_by varchar(128), \
             claimed_at timestamptz, created_at timestamptz NOT NULL, dispatched_at timestamptz) \
             ON COMMIT DROP",
        )
        .await
        .expect("create transaction-local outbox fixture");
        txn.execute_unprepared(
            "CREATE TEMP TABLE outbox_dispatch_attempts (
                id uuid PRIMARY KEY, event_id uuid NOT NULL, claim_token text NOT NULL,
                started_at timestamptz NOT NULL, finished_at timestamptz, state text NOT NULL
             ) ON COMMIT DROP;
             CREATE TEMP TABLE outbox_delivery_checkpoints (
                event_id uuid PRIMARY KEY, route_key text NOT NULL, local_required boolean,
                primary_confirmed_at timestamptz
             ) ON COMMIT DROP;
             CREATE TEMP TABLE sys_event_consumer_receipts (
                outbox_event_id uuid NOT NULL, consumer_key text NOT NULL,
                event_type text NOT NULL, acknowledged_at timestamptz NOT NULL,
                PRIMARY KEY (outbox_event_id, consumer_key)
             ) ON COMMIT DROP;
             CREATE TEMP TABLE outbox_attempt_settlements (
                attempt_id uuid PRIMARY KEY, event_id uuid NOT NULL, expected_state text NOT NULL
             ) ON COMMIT DROP;
             CREATE TEMP TABLE outbox_primary_attempts (
                event_id uuid PRIMARY KEY, attempt_id uuid NOT NULL, legacy_inferred boolean NOT NULL
             ) ON COMMIT DROP",
        )
        .await
        .expect("create transaction-local attempt fixture");

        let owner = Uuid::new_v4();
        let foreign = Uuid::new_v4();
        let mut ids = Vec::new();
        for (tenant_id, payload) in [
            (Some(owner), serde_json::json!({"tenant_id": foreign})),
            (
                None,
                serde_json::json!({"tenant_id": owner, "event": {"tenant_id": foreign}}),
            ),
            (None, serde_json::json!({"event": {"tenant_id": owner}})),
            (
                None,
                serde_json::json!({"tenant_id": null, "event": {"tenant_id": foreign}}),
            ),
            (
                None,
                serde_json::json!({"tenant_id": "invalid", "event": {"tenant_id": foreign}}),
            ),
        ] {
            let id = Uuid::new_v4();
            entity::ActiveModel {
                id: Set(id),
                tenant_id: Set(tenant_id),
                event_type: Set("sample.failed".to_string()),
                schema_version: Set(1),
                payload: Set(payload),
                status: Set(SysEventStatus::Failed),
                retry_count: Set(1),
                next_attempt_at: Set(None),
                last_error: Set(None),
                claimed_by: Set(None),
                claimed_at: Set(None),
                created_at: Set(Utc::now()),
                dispatched_at: Set(None),
            }
            .insert(&txn)
            .await
            .expect("insert fixture event");
            ids.push(id);
        }

        let scoped = |tenant_id| {
            entity::Entity::find()
                .filter(entity::Column::Status.eq(SysEventStatus::Failed))
                .filter(super::sys_event_tenant_condition(
                    DbBackend::Postgres,
                    tenant_id,
                ))
        };
        assert_eq!(scoped(owner).count(&txn).await.expect("owner count"), 3);
        assert_eq!(scoped(foreign).count(&txn).await.expect("foreign count"), 0);
        for id in &ids {
            assert!(requeue_failed_event(&txn, foreign, *id, 0).await.is_err());
        }
        // A genuine unresolved attempt is a terminal validation refusal.
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO outbox_dispatch_attempts (id, event_id, claim_token, started_at, state) VALUES ($1, $2, 'test-claim', clock_timestamp(), 'open')",
            [Uuid::new_v4().into(), ids[0].into()],
        )).await.unwrap();
        assert!(matches!(
            requeue_failed_event(&txn, owner, ids[0], 0).await,
            Err(Error::BadRequest(_))
        ));
        txn.execute_unprepared("DELETE FROM outbox_dispatch_attempts")
            .await
            .unwrap();
        // Suppression is not proof of an ineligible event.
        txn.execute_unprepared(
            "CREATE FUNCTION pg_temp.suppress_requeue() RETURNS trigger LANGUAGE plpgsql AS $requeue$ BEGIN RETURN NULL; END $requeue$;
             CREATE TRIGGER suppress_requeue BEFORE UPDATE ON sys_events
             FOR EACH ROW EXECUTE FUNCTION pg_temp.suppress_requeue()"
        ).await.unwrap();
        assert!(matches!(
            requeue_failed_event(&txn, owner, ids[0], 0).await,
            Err(Error::InternalServerError)
        ));
        txn.execute_unprepared("DROP TRIGGER suppress_requeue ON sys_events")
            .await
            .unwrap();
        // Exercise all five nonempty projections and a page boundary in
        // the transaction-local fixture. Changing content without changing
        // row counts must be detected.
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO outbox_dispatch_attempts (id, event_id, claim_token, started_at, finished_at, state) SELECT md5(i::text)::uuid, $1, i::text, clock_timestamp(), clock_timestamp(), 'uncertain' FROM generate_series(1, 257) AS series(i)",
            [ids[0].into()],
        )).await.unwrap();
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO outbox_delivery_checkpoints (event_id, route_key, local_required, primary_confirmed_at) VALUES ($1, 'fixture-route', false, clock_timestamp())",
            [ids[0].into()],
        )).await.unwrap();
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO sys_event_consumer_receipts (outbox_event_id, consumer_key, event_type, acknowledged_at) SELECT $1, i::text, 'sample.failed', clock_timestamp() FROM generate_series(1, 257) AS series(i)",
            [ids[0].into()],
        )).await.unwrap();
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO outbox_attempt_settlements (attempt_id, event_id, expected_state) SELECT id, event_id, state FROM outbox_dispatch_attempts WHERE event_id = $1",
            [ids[0].into()],
        ))
        .await
        .unwrap();
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO outbox_primary_attempts (event_id, attempt_id, legacy_inferred) VALUES ($1, md5('1')::uuid, false)",
            [ids[0].into()],
        ))
        .await
        .unwrap();
        let history = rustok_outbox::replay_audit::ReplayHistorySnapshot::capture(&txn, ids[0])
            .await
            .unwrap();
        for sql in [
            "UPDATE outbox_dispatch_attempts SET state = 'not_started' WHERE claim_token = '257'",
            "UPDATE outbox_delivery_checkpoints SET route_key = 'unexpected'",
            "UPDATE sys_event_consumer_receipts SET event_type = 'unexpected' WHERE consumer_key = '99'",
            "UPDATE outbox_attempt_settlements SET expected_state = 'confirmed' WHERE attempt_id = md5('257')::uuid",
            "UPDATE outbox_primary_attempts SET legacy_inferred = true",
            "UPDATE outbox_primary_attempts SET attempt_id = md5('2')::uuid",
            "DELETE FROM outbox_attempt_settlements WHERE attempt_id = md5('257')::uuid",
            "DELETE FROM outbox_primary_attempts",
        ] {
            let nested = txn.begin().await.unwrap();
            nested.execute_unprepared(sql).await.unwrap();
            assert!(history.verify(&nested, ids[0]).await.is_err(), "{sql}");
            nested.rollback().await.unwrap();
            history.verify(&txn, ids[0]).await.unwrap();
        }
        for id in &ids[..3] {
            requeue_failed_event(&txn, owner, *id, 0)
                .await
                .expect("owner can requeue event");
        }
        assert_eq!(
            scoped(owner)
                .count(&txn)
                .await
                .expect("remaining DLQ count"),
            0
        );
        assert_eq!(
            entity::Entity::find()
                .filter(entity::Column::Status.eq(SysEventStatus::Pending))
                .count(&txn)
                .await
                .expect("requeued count"),
            3
        );
        history.verify(&txn, ids[0]).await.unwrap();
        txn.rollback().await.expect("rollback temporary fixture");
    }

    #[tokio::test]
    async fn dlq_total_counts_matches_beyond_bounded_page() {
        use super::sys_event_tenant_condition;
        use sea_orm::{ColumnTrait, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect};

        let db = Database::connect("sqlite::memory:")
            .await
            .expect("connect sqlite");
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .expect("create sys_events");
        let tenant_id = Uuid::new_v4();
        for _ in 0..3 {
            seed_failed_event(
                &db,
                Some(tenant_id),
                "sample.failed",
                serde_json::json!({"tenant_id": tenant_id}),
            )
            .await;
        }

        let query = entity::Entity::find()
            .filter(entity::Column::Status.eq(SysEventStatus::Failed))
            .filter(sys_event_tenant_condition(DbBackend::Sqlite, tenant_id))
            .order_by_desc(entity::Column::CreatedAt)
            .order_by_desc(entity::Column::Id);
        let total = query.clone().count(&db).await.expect("total matched");
        let limited = query.limit(2).all(&db).await.expect("bounded page");
        assert_eq!(total, 3);
        assert_eq!(limited.len(), 2);
    }

    #[tokio::test]
    async fn dlq_scope_prefers_canonical_tenant_and_replay_is_atomic() {
        use super::sys_event_tenant_condition;
        use sea_orm::{ColumnTrait, PaginatorTrait, QueryFilter};

        let db = Database::connect("sqlite::memory:")
            .await
            .expect("connect sqlite");
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .expect("create sys_events");

        let owning_tenant = Uuid::new_v4();
        let foreign_tenant = Uuid::new_v4();
        // An unbackfilled row must prefer its canonical JSON tenant over legacy data.
        let event_id = seed_failed_event(
            &db,
            None,
            "sample.failed",
            serde_json::json!({
                "tenant_id": owning_tenant,
                "event": {"tenant_id": foreign_tenant}
            }),
        )
        .await;

        let count_for = |tenant_id| {
            entity::Entity::find()
                .filter(entity::Column::Status.eq(SysEventStatus::Failed))
                .filter(sys_event_tenant_condition(DbBackend::Sqlite, tenant_id))
        };
        assert_eq!(count_for(owning_tenant).count(&db).await.unwrap(), 1);
        assert_eq!(count_for(foreign_tenant).count(&db).await.unwrap(), 0);

        // The foreign tenant cannot turn a failed event into a pending one
        // even when the caller knows the event UUID.
        assert!(
            requeue_failed_event(&db, foreign_tenant, event_id, 0)
                .await
                .is_err()
        );
        assert_eq!(
            entity::Entity::find_by_id(event_id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .status,
            SysEventStatus::Failed
        );

        super::replay_with_receipt(
            &db,
            owning_tenant,
            Uuid::new_v4(),
            None,
            event_id,
            Uuid::new_v4(),
            0,
        )
        .await
        .expect("canonical tenant can requeue its own failed event");
        assert_eq!(
            entity::Entity::find_by_id(event_id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .status,
            SysEventStatus::Pending
        );
    }

    #[tokio::test]
    async fn suppressed_requeue_is_retryable_and_does_not_poison_receipt() {
        use sea_orm::{ConnectionTrait, Statement};
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("connect sqlite");
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .expect("create sys_events");
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let key = Uuid::new_v4();
        let id = seed_failed_event(
            &db,
            Some(tenant),
            "sample.failed",
            serde_json::json!({"tenant_id": tenant}),
        )
        .await;
        let before = entity::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        db.execute_unprepared(
            "CREATE TRIGGER suppress_requeue BEFORE UPDATE OF status ON sys_events
             WHEN OLD.status = 'failed' AND NEW.status = 'pending'
             BEGIN SELECT RAISE(IGNORE); END",
        )
        .await
        .unwrap();
        for _ in 0..2 {
            let error = super::replay_with_receipt(&db, tenant, actor, None, id, key, 0)
                .await
                .unwrap_err();
            assert!(
                error.retryable,
                "suppressed write must not become a terminal refusal"
            );
            assert_eq!(error.code, "outbox.dlq_replay_unavailable");
            assert_eq!(
                entity::Entity::find_by_id(id)
                    .one(&db)
                    .await
                    .unwrap()
                    .as_ref(),
                Some(&before)
            );
            let generation = db
                .query_one_raw(Statement::from_string(
                    DbBackend::Sqlite,
                    "SELECT replay_generation FROM sys_events",
                ))
                .await
                .unwrap()
                .unwrap()
                .try_get::<i64>("", "replay_generation")
                .unwrap();
            assert_eq!(generation, 0);
            let audit = db
                .query_all_raw(Statement::from_string(
                    DbBackend::Sqlite,
                    "SELECT * FROM outbox_dlq_replay_audit",
                ))
                .await
                .unwrap();
            assert!(audit.is_empty());
        }
        db.execute_unprepared("DROP TRIGGER suppress_requeue")
            .await
            .unwrap();
        super::replay_with_receipt(&db, tenant, actor, None, id, key, 0)
            .await
            .unwrap();
        super::replay_with_receipt(&db, tenant, actor, None, id, key, 0)
            .await
            .unwrap();
        assert_eq!(
            entity::Entity::find_by_id(id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .status,
            SysEventStatus::Pending
        );
        let generation = db
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT replay_generation FROM sys_events",
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get::<i64>("", "replay_generation")
            .unwrap();
        assert_eq!(generation, 1);
        let audit = db
            .query_all_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT * FROM outbox_dlq_replay_audit",
            ))
            .await
            .unwrap();
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].try_get::<i64>("", "replay_generation").unwrap(), 0);
    }

    #[tokio::test]
    async fn revoked_operator_session_cannot_replay_a_retained_success() {
        use crate::models::{sessions, tenants, users};
        use crate::services::auth_admin_mutation_provider::ServerAuthAdminMutationProvider;
        use crate::services::rbac_request_scope::{
            RbacRequestScope, bind_admin_context, with_rbac_request_scope,
        };
        use crate::services::server_runtime_context::ServerRuntimeContext;
        use rustok_api::AuthPrincipalKind;
        use rustok_core::UserRole;
        use rustok_migrations::SqliteTestMigrator;
        use rustok_test_utils::db::setup_test_db_with_migrations;
        use sea_orm::{ConnectionTrait, Statement, TransactionTrait};

        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        let tenant = tenants::ActiveModel::new("Operator tenant", "dlq-operator-authority")
            .insert(&db)
            .await
            .unwrap();
        let actor = users::ActiveModel::new(tenant.id, "operator@example.test", "hash")
            .insert(&db)
            .await
            .unwrap();
        let tx = db.begin().await.unwrap();
        rustok_rbac::RbacRoleAssignmentDbWriter::assign_role_on(
            &tx,
            tenant.id,
            actor.id,
            UserRole::SuperAdmin,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let session = sessions::ActiveModel::new(
            tenant.id,
            actor.id,
            "dlq-operator-session-digest".to_string(),
            Utc::now() + chrono::Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .unwrap();
        let current = crate::extractors::auth::CurrentUser {
            user: actor.clone(),
            session_id: session.id,
            permissions: vec![Permission::new(Resource::Logs, Action::Manage)],
            inferred_role: UserRole::SuperAdmin,
            actor_kind: rustok_core::SecurityActorKind::User,
            principal_kind: AuthPrincipalKind::DirectUser,
            client_id: None,
            scopes: Vec::new(),
            grant_type: "direct".to_string(),
            access_token_expires_at: Utc::now() + chrono::Duration::minutes(10),
            rbac_epoch: crate::services::rbac_runtime::request_authority_epoch(tenant.id, actor.id)
                .unwrap(),
            static_authority_revision: Some(std::sync::Arc::new(
                rustok_rbac::read_static_actor_authority_revision_on(&db, tenant.id, actor.id)
                    .await
                    .unwrap(),
            )),
            oauth_credential: None,
            module_policy_authority: None,
        };
        let runtime = ServerRuntimeContext::new(db.clone(), Default::default());
        let provider = ServerAuthAdminMutationProvider::new(
            &runtime,
            crate::auth::test_auth_config("aB3!zY7@qW8#eR2$".repeat(4)),
        );
        let id = seed_failed_event(
            &db,
            Some(tenant.id),
            "sample.failed",
            serde_json::json!({"tenant_id": tenant.id}),
        )
        .await;
        let key = Uuid::new_v4();
        let scope = || RbacRequestScope::authenticated(&current, current.access_token_expires_at);
        with_rbac_request_scope(Some(scope()), async {
            let context =
                bind_admin_context(tenant.id, actor.id, AuthPrincipalKind::DirectUser, None)
                    .unwrap();
            super::replay_with_authority(
                &db,
                tenant.id,
                actor.id,
                None,
                id,
                key,
                0,
                super::ReplayAuthority::Live {
                    provider: &provider,
                    context: &context,
                },
            )
            .await
            .unwrap();
        })
        .await;
        sessions::ActiveModel {
            id: Set(session.id),
            revoked_at: Set(Some(Utc::now().into())),
            ..Default::default()
        }
        .update(&db)
        .await
        .unwrap();
        with_rbac_request_scope(Some(scope()), async {
            let context =
                bind_admin_context(tenant.id, actor.id, AuthPrincipalKind::DirectUser, None)
                    .unwrap();
            let error = super::replay_with_authority(
                &db,
                tenant.id,
                actor.id,
                None,
                id,
                key,
                0,
                super::ReplayAuthority::Live {
                    provider: &provider,
                    context: &context,
                },
            )
            .await
            .unwrap_err();
            assert_eq!(error.code, "outbox.dlq_operator_denied");
        })
        .await;
        assert_eq!(
            db.query_all_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT * FROM outbox_dlq_replay_audit"
            ))
            .await
            .unwrap()
            .len(),
            1
        );
    }

    #[tokio::test]
    async fn replay_authority_denial_at_commit_rolls_back_and_fences_retained_outcomes() {
        use sea_orm::{ConnectionTrait, Statement};
        let db = Database::connect("sqlite::memory:").await.unwrap();
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let id = seed_failed_event(
            &db,
            Some(tenant),
            "sample.failed",
            serde_json::json!({"tenant_id": tenant}),
        )
        .await;
        let key = Uuid::new_v4();
        let before = entity::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let denied = || super::ReplayAuthority::Fixture { deny_commit: true };
        let error = super::replay_with_authority(&db, tenant, actor, None, id, key, 0, denied())
            .await
            .unwrap_err();
        assert_eq!(error.code, "outbox.dlq_operator_denied");
        assert_eq!(
            entity::Entity::find_by_id(id)
                .one(&db)
                .await
                .unwrap()
                .as_ref(),
            Some(&before)
        );
        assert!(
            db.query_all_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT * FROM outbox_dlq_replay_audit"
            ))
            .await
            .unwrap()
            .is_empty()
        );
        super::replay_with_receipt(&db, tenant, actor, None, id, key, 0)
            .await
            .unwrap();
        let error = super::replay_with_authority(&db, tenant, actor, None, id, key, 0, denied())
            .await
            .unwrap_err();
        assert_eq!(
            error.code, "outbox.dlq_operator_denied",
            "retained success cannot bypass authorization"
        );

        let refusal_key = Uuid::new_v4();
        let error =
            super::replay_with_authority(&db, tenant, actor, None, id, refusal_key, 1, denied())
                .await
                .unwrap_err();
        assert_eq!(error.code, "outbox.dlq_operator_denied");
        let refused = super::replay_with_receipt(&db, tenant, actor, None, id, refusal_key, 1)
            .await
            .unwrap_err();
        assert_eq!(refused.code, "outbox.dlq_replay_not_failed");
        let error =
            super::replay_with_authority(&db, tenant, actor, None, id, refusal_key, 1, denied())
                .await
                .unwrap_err();
        assert_eq!(
            error.code, "outbox.dlq_operator_denied",
            "retained refusal cannot bypass authorization"
        );
        assert_eq!(
            db.query_all_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT * FROM outbox_dlq_replay_audit"
            ))
            .await
            .unwrap()
            .len(),
            1
        );
    }

    #[tokio::test]
    async fn replay_rolls_back_history_changes_during_requeue_and_receipt_settlement() {
        use rustok_outbox::OutboxConsumer;
        use sea_orm::{ConnectionTrait, Statement, TransactionTrait};
        let db = Database::connect("sqlite::memory:").await.unwrap();
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let id = seed_failed_event(
            &db,
            Some(tenant),
            "sample.failed",
            serde_json::json!({"tenant_id": tenant}),
        )
        .await;
        let key = Uuid::new_v4();
        let consumer = OutboxConsumer::new(db.clone());
        for key in ["existing.consumer", "unexpected.consumer"] {
            consumer
                .register_required_event_types(key, &["sample.failed".to_string()])
                .await
                .unwrap();
        }
        consumer
            .acknowledge_existing("existing.consumer", id)
            .await
            .unwrap();
        let before = entity::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let read_history = db.begin().await.unwrap();
        let history =
            rustok_outbox::replay_audit::ReplayHistorySnapshot::capture(&read_history, id)
                .await
                .unwrap();
        read_history.commit().await.unwrap();

        // Both fault injections use a legal consumer receipt INSERT, without
        // dropping the built-in immutability or source ownership guards.
        for sql in [
            "CREATE TRIGGER unexpected_ack AFTER UPDATE OF status ON sys_events
             WHEN OLD.status = 'failed' AND NEW.status = 'pending'
             BEGIN
               INSERT INTO sys_event_consumer_receipts (outbox_event_id, consumer_key, event_type, acknowledged_at)
               VALUES (NEW.id, 'unexpected.consumer', NEW.event_type, CURRENT_TIMESTAMP);
             END",
            "CREATE TRIGGER unexpected_ack AFTER UPDATE OF status ON owner_operation_receipts
             WHEN NEW.status = 'completed' AND NEW.owner_slug = 'outbox' AND NEW.operation = 'dlq-replay'
             BEGIN
               INSERT INTO sys_event_consumer_receipts (outbox_event_id, consumer_key, event_type, acknowledged_at)
               SELECT id, 'unexpected.consumer', event_type, CURRENT_TIMESTAMP FROM sys_events;
             END",
        ] {
            db.execute_unprepared(sql).await.unwrap();
            let error = super::replay_with_receipt(&db, tenant, actor, None, id, key, 0).await.unwrap_err();
            assert!(error.retryable);
            assert_eq!(entity::Entity::find_by_id(id).one(&db).await.unwrap().as_ref(), Some(&before));
            let verify = db.begin().await.unwrap();
            history.verify(&verify, id).await.unwrap();
            let generation = verify.query_one_raw(Statement::from_string(
                DbBackend::Sqlite, "SELECT replay_generation FROM sys_events",
            )).await.unwrap().unwrap().try_get::<i64>("", "replay_generation").unwrap();
            assert_eq!(generation, 0);
            let audit = verify.query_all_raw(Statement::from_string(
                DbBackend::Sqlite, "SELECT * FROM outbox_dlq_replay_audit",
            )).await.unwrap();
            assert!(audit.is_empty());
            verify.commit().await.unwrap();
            db.execute_unprepared("DROP TRIGGER unexpected_ack").await.unwrap();
        }
        super::replay_with_receipt(&db, tenant, actor, None, id, key, 0)
            .await
            .unwrap();
        let verify = db.begin().await.unwrap();
        history.verify(&verify, id).await.unwrap();
        let generation = verify
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT replay_generation FROM sys_events",
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get::<i64>("", "replay_generation")
            .unwrap();
        assert_eq!(generation, 1);
        assert_eq!(
            verify
                .query_all_raw(Statement::from_string(
                    DbBackend::Sqlite,
                    "SELECT * FROM outbox_dlq_replay_audit",
                ))
                .await
                .unwrap()
                .len(),
            1
        );
        verify.commit().await.unwrap();
    }

    #[tokio::test]
    async fn replay_audit_requires_the_exact_live_receipt_request() {
        use rustok_outbox::{
            idempotency::{self, Admission, Lease, OwnerOperationScope},
            replay_audit,
        };
        use sea_orm::{ConnectionTrait, Statement, TransactionTrait};
        let db = Database::connect("sqlite::memory:").await.unwrap();
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let client = Uuid::new_v4();
        let id = seed_failed_event(
            &db,
            Some(tenant),
            "sample.failed",
            serde_json::json!({"tenant_id": tenant}),
        )
        .await;
        let request = replay_audit::request(id, actor, Some(client), 0);
        // Preserve the deployed request identity and serialization.
        assert_eq!(
            request,
            serde_json::json!({"event_id": id, "actor_id": actor, "client_id": client, "replay_generation": 0})
        );
        let Admission::Run(lease) = idempotency::admit(
            &db,
            OwnerOperationScope::Tenant(tenant),
            "outbox",
            "audit-binding-test",
            "dlq-replay",
            &request,
        )
        .await
        .unwrap() else {
            panic!("fresh receipt")
        };
        let txn = db.begin().await.unwrap();
        idempotency::lock_current(&txn, lease).await.unwrap();
        requeue_failed_event(&txn, tenant, id, 0).await.unwrap();
        let exact = replay_audit::ReplayAuditIdentity {
            operation_id: lease.operation_id,
            tenant_id: tenant,
            actor_id: actor,
            client_id: Some(client),
            event_id: id,
            generation: 0,
        };
        for wrong in [
            replay_audit::ReplayAuditIdentity {
                actor_id: Uuid::new_v4(),
                ..exact
            },
            replay_audit::ReplayAuditIdentity {
                client_id: None,
                ..exact
            },
            replay_audit::ReplayAuditIdentity {
                client_id: Some(Uuid::new_v4()),
                ..exact
            },
            replay_audit::ReplayAuditIdentity {
                event_id: Uuid::new_v4(),
                ..exact
            },
            replay_audit::ReplayAuditIdentity {
                generation: 1,
                ..exact
            },
            replay_audit::ReplayAuditIdentity {
                tenant_id: Uuid::new_v4(),
                ..exact
            },
            replay_audit::ReplayAuditIdentity {
                operation_id: Uuid::new_v4(),
                ..exact
            },
        ] {
            assert!(
                replay_audit::append(&txn, lease, wrong).await.is_err(),
                "{wrong:?}"
            );
        }
        let stale = Lease {
            operation_id: lease.operation_id,
            token: Uuid::new_v4(),
        };
        assert!(replay_audit::append(&txn, stale, exact).await.is_err());
        let rows = txn
            .query_all_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT * FROM outbox_dlq_replay_audit",
            ))
            .await
            .unwrap();
        assert!(rows.is_empty());
        // A privileged raw INSERT with otherwise matching authority cannot
        // manufacture an audit timestamp before its parents or in the future.
        for timestamp in [0_i64, i64::MAX] {
            let sql = format!(
                "INSERT INTO outbox_dlq_replay_audit
                 (operation_id,event_id,tenant_id,actor_id,client_id,replay_generation,recorded_at_ms)
                 VALUES ('{}','{}','{}','{}','{}',0,{timestamp})",
                lease.operation_id, id, tenant, actor, client,
            );
            assert!(txn.execute_unprepared(&sql).await.is_err());
        }
        let record = replay_audit::append(&txn, lease, exact).await.unwrap();
        idempotency::complete(
            &txn,
            lease,
            &serde_json::json!({"id": id, "status": "requeued"}),
        )
        .await
        .unwrap();
        replay_audit::verify(&txn, &record).await.unwrap();
        txn.commit().await.unwrap();
        let rows = db
            .query_all_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT * FROM outbox_dlq_replay_audit",
            ))
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].try_get::<String>("", "actor_id").unwrap(),
            actor.to_string()
        );
    }

    #[tokio::test]
    async fn replay_audit_failure_rolls_back_requeue_and_allows_same_key_retry() {
        use sea_orm::{ConnectionTrait, Statement};
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("connect sqlite");
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .expect("create sys_events");
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let client = Uuid::new_v4();
        let key = Uuid::new_v4();
        let id = seed_failed_event(
            &db,
            Some(tenant),
            "sample.failed",
            serde_json::json!({"tenant_id": tenant}),
        )
        .await;
        let before = entity::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        db.execute_unprepared(
            "CREATE TRIGGER suppress_replay_audit BEFORE INSERT ON outbox_dlq_replay_audit
             BEGIN SELECT RAISE(IGNORE); END",
        )
        .await
        .unwrap();
        assert!(
            super::replay_with_receipt(&db, tenant, actor, Some(client), id, key, 0)
                .await
                .is_err()
        );
        assert_eq!(
            entity::Entity::find_by_id(id).one(&db).await.unwrap(),
            Some(before)
        );
        db.execute_unprepared("DROP TRIGGER suppress_replay_audit")
            .await
            .unwrap();
        super::replay_with_receipt(&db, tenant, actor, Some(client), id, key, 0)
            .await
            .unwrap();
        super::replay_with_receipt(&db, tenant, actor, Some(client), id, key, 0)
            .await
            .unwrap();
        let rows = db
            .query_all_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT * FROM outbox_dlq_replay_audit",
            ))
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].try_get::<String>("", "event_id").unwrap(),
            id.to_string()
        );
        assert_eq!(
            rows[0].try_get::<String>("", "tenant_id").unwrap(),
            tenant.to_string()
        );
        assert_eq!(
            rows[0].try_get::<String>("", "actor_id").unwrap(),
            actor.to_string()
        );
        assert_eq!(
            rows[0].try_get::<String>("", "client_id").unwrap(),
            client.to_string()
        );
        assert_eq!(rows[0].try_get::<i64>("", "replay_generation").unwrap(), 0);
        for sql in [
            "UPDATE outbox_dlq_replay_audit SET replay_generation = 99",
            "DELETE FROM outbox_dlq_replay_audit",
            "INSERT OR REPLACE INTO outbox_dlq_replay_audit SELECT * FROM outbox_dlq_replay_audit",
        ] {
            assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
        }
        let relay = OutboxRelay::new(db.clone(), Arc::new(OutboxTransport::new(db.clone())));
        assert_eq!(relay.process_pending_once(Some(1)).await.unwrap(), 1);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let report = rustok_outbox::OutboxRetention::new(db.clone())
            .with_config(rustok_outbox::OutboxRetentionConfig {
                failed_retention: Some(chrono::Duration::milliseconds(1)),
                receipt_retention: Some(chrono::Duration::milliseconds(1)),
                ..Default::default()
            })
            .prune_once()
            .await
            .unwrap();
        assert_eq!(report.pruned_failed, 1);
        assert_eq!(report.pruned_receipts, 1);
        assert!(
            entity::Entity::find_by_id(id)
                .one(&db)
                .await
                .unwrap()
                .is_none()
        );
        let rows = db
            .query_all_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT * FROM outbox_dlq_replay_audit",
            ))
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].try_get::<String>("", "event_id").unwrap(),
            id.to_string()
        );
        assert_eq!(
            rows[0].try_get::<String>("", "actor_id").unwrap(),
            actor.to_string()
        );
    }

    #[tokio::test]
    async fn retained_replay_receipt_does_not_requeue_a_later_dlq_cycle() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("connect sqlite");
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .expect("create sys_events");
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let key = Uuid::new_v4();
        let id = seed_failed_event(
            &db,
            Some(tenant),
            "sample.failed",
            serde_json::json!({"tenant_id": tenant}),
        )
        .await;
        super::replay_with_receipt(&db, tenant, actor, None, id, key, 0)
            .await
            .unwrap();
        let relay = OutboxRelay::new(db.clone(), Arc::new(OutboxTransport::new(db.clone())));
        assert_eq!(relay.process_pending_once(Some(1)).await.unwrap(), 1);
        let failed = entity::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(failed.status, SysEventStatus::Failed);
        super::replay_with_receipt(&db, tenant, actor, None, id, key, 0)
            .await
            .unwrap();
        assert_eq!(
            entity::Entity::find_by_id(id).one(&db).await.unwrap(),
            Some(failed)
        );
        assert!(
            super::replay_with_receipt(&db, tenant, actor, None, Uuid::new_v4(), key, 0)
                .await
                .is_err()
        );
        // A fresh key has no retained receipt: the old generation must
        // independently reject it, including after receipt retention.
        let stale = super::replay_with_receipt(&db, tenant, actor, None, id, Uuid::new_v4(), 0)
            .await
            .unwrap_err();
        assert_eq!(stale.kind, rustok_api::PortErrorKind::Conflict);
        super::replay_with_receipt(&db, tenant, actor, None, id, Uuid::new_v4(), 1)
            .await
            .unwrap();
        assert_eq!(
            entity::Entity::find_by_id(id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .status,
            SysEventStatus::Pending
        );
    }

    #[tokio::test]
    async fn retained_success_requires_permanent_replay_audit() {
        use sea_orm::ConnectionTrait;
        let db = Database::connect("sqlite::memory:").await.unwrap();
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let key = Uuid::new_v4();
        let client = Some(Uuid::new_v4());
        let id = seed_failed_event(
            &db,
            Some(tenant),
            "sample.failed",
            serde_json::json!({"tenant_id": tenant}),
        )
        .await;
        super::replay_with_receipt(&db, tenant, actor, client, id, key, 0)
            .await
            .unwrap();
        super::replay_with_receipt(&db, tenant, actor, client, id, key, 0)
            .await
            .unwrap();
        let before = entity::Entity::find_by_id(id).one(&db).await.unwrap();

        // Explicit privileged corruption injection must bypass the new FK
        // as well as the original immutable audit guard.
        rustok_outbox::migration::drop_outbox_replay_audit_obligation(&SchemaManager::new(&db))
            .await
            .unwrap();
        db.execute_unprepared("DROP TRIGGER outbox_dlq_replay_audit_no_delete")
            .await
            .unwrap();
        db.execute_unprepared("DELETE FROM outbox_dlq_replay_audit")
            .await
            .unwrap();
        let error = super::replay_with_receipt(&db, tenant, actor, client, id, key, 0)
            .await
            .expect_err("retained success requires its audit");
        assert_eq!(error.code, "outbox.dlq_replay_unavailable");
        assert_eq!(
            entity::Entity::find_by_id(id).one(&db).await.unwrap(),
            before
        );
    }

    #[tokio::test]
    async fn replay_refusal_is_retained_after_event_fails_again() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("connect sqlite");
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .expect("create sys_events");
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let id = seed_failed_event(
            &db,
            Some(tenant),
            "sample.failed",
            serde_json::json!({"tenant_id": tenant}),
        )
        .await;
        super::replay_with_receipt(&db, tenant, actor, None, id, Uuid::new_v4(), 0)
            .await
            .unwrap();
        let key = Uuid::new_v4();
        let first = super::replay_with_receipt(&db, tenant, actor, None, id, key, 1)
            .await
            .unwrap_err();
        assert_eq!(first.kind, rustok_api::PortErrorKind::Validation);
        let relay = OutboxRelay::new(db.clone(), Arc::new(OutboxTransport::new(db.clone())));
        assert_eq!(relay.process_pending_once(Some(1)).await.unwrap(), 1);
        let again = super::replay_with_receipt(&db, tenant, actor, None, id, key, 1)
            .await
            .unwrap_err();
        assert_eq!(again.code, first.code);
        assert_eq!(
            entity::Entity::find_by_id(id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .status,
            SysEventStatus::Failed
        );
    }

    #[tokio::test]
    async fn replay_generation_rejects_direct_reset_and_unfenced_state_edge() {
        use sea_orm::ConnectionTrait;
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("connect sqlite");
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .expect("create sys_events");
        let tenant = Uuid::new_v4();
        let id = seed_failed_event(
            &db,
            Some(tenant),
            "sample.failed",
            serde_json::json!({"tenant_id": tenant}),
        )
        .await;
        for sql in [
            "UPDATE sys_events SET replay_generation = 1",
            "UPDATE sys_events SET status = 'pending', retry_count = 0, last_error = NULL",
            "UPDATE sys_events SET status = 'pending', retry_count = 0, last_error = NULL, replay_generation = 2",
        ] {
            assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
        }
        super::replay_with_receipt(&db, tenant, Uuid::new_v4(), None, id, Uuid::new_v4(), 0)
            .await
            .unwrap();
        assert!(
            db.execute_unprepared("UPDATE sys_events SET replay_generation = 0")
                .await
                .is_err()
        );
        let row = db
            .query_one_raw(sea_orm::Statement::from_string(
                DbBackend::Sqlite,
                "SELECT replay_generation FROM sys_events",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<i64>("", "replay_generation").unwrap(), 1);
    }

    #[tokio::test]
    async fn replay_readback_mismatch_rolls_back_on_plain_connection() {
        use sea_orm::ConnectionTrait;
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("connect sqlite");
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .expect("create sys_events");
        let tenant_id = Uuid::new_v4();
        let id = seed_failed_event(
            &db,
            Some(tenant_id),
            "sample.failed",
            serde_json::json!({"tenant_id": tenant_id}),
        )
        .await;
        let before = entity::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        // Isolate full-row readback from schema enforcement.
        db.execute_unprepared("DROP TRIGGER outbox_event_envelope_guard")
            .await
            .unwrap();
        db.execute_unprepared(
            "CREATE TRIGGER rewrite_replay AFTER UPDATE OF status ON sys_events
             WHEN OLD.status = 'failed' AND NEW.status = 'pending'
             BEGIN UPDATE sys_events SET event_type = 'unexpected.rewrite' WHERE id = NEW.id; END",
        )
        .await
        .unwrap();
        assert!(requeue_failed_event(&db, tenant_id, id, 0).await.is_err());
        assert_eq!(
            entity::Entity::find_by_id(id).one(&db).await.unwrap(),
            Some(before)
        );
        db.execute_unprepared("DROP TRIGGER rewrite_replay")
            .await
            .unwrap();
        super::replay_with_receipt(&db, tenant_id, Uuid::new_v4(), None, id, Uuid::new_v4(), 0)
            .await
            .unwrap();
        let saved = entity::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(saved.event_type, "sample.failed");
        assert_eq!(saved.status, SysEventStatus::Pending);
    }

    #[tokio::test]
    async fn concurrent_dlq_replay_has_exactly_one_winner() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("connect sqlite");
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .expect("create sys_events");
        let tenant_id = Uuid::new_v4();
        let id = seed_failed_event(
            &db,
            Some(tenant_id),
            "sample.failed",
            serde_json::json!({"tenant_id": tenant_id}),
        )
        .await;

        let (first, second) = tokio::join!(
            super::replay_with_receipt(&db, tenant_id, Uuid::new_v4(), None, id, Uuid::new_v4(), 0),
            super::replay_with_receipt(&db, tenant_id, Uuid::new_v4(), None, id, Uuid::new_v4(), 0),
        );
        assert_ne!(first.is_ok(), second.is_ok(), "only one replay may win");
        let saved = entity::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(saved.status, SysEventStatus::Pending);
        assert_eq!(saved.retry_count, 0);
        assert!(saved.last_error.is_none());
        assert!(saved.claimed_by.is_none());
        assert!(saved.claimed_at.is_none());
    }

    #[tokio::test]
    async fn dlq_legacy_tenant_fallback_requires_missing_canonical_key() {
        use super::sys_event_tenant_condition;
        use sea_orm::{PaginatorTrait, QueryFilter};

        let db = Database::connect("sqlite::memory:")
            .await
            .expect("connect sqlite");
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .expect("create sys_events");

        let tenant_id = Uuid::new_v4();
        let id = seed_failed_event(
            &db,
            None,
            "legacy.failed",
            serde_json::json!({"event": {"tenant_id": tenant_id}}),
        )
        .await;
        assert_eq!(
            entity::Entity::find()
                .filter(sys_event_tenant_condition(DbBackend::Sqlite, tenant_id))
                .count(&db)
                .await
                .unwrap(),
            1
        );
        super::replay_with_receipt(&db, tenant_id, Uuid::new_v4(), None, id, Uuid::new_v4(), 0)
            .await
            .expect("legacy tenant fallback should remain usable");
    }

    #[test]
    fn dlq_query_deserializes_with_defaults() {
        let query: super::DlqQuery = serde_json::from_str("{}").expect("deserialize empty query");
        assert_eq!(query.limit, 100);
        assert!(query.event_type.is_none());
        assert!(query.created_after.is_none());
    }

    #[test]
    fn dlq_query_event_type_trimming() {
        let raw = "   custom.event.type   ";
        let trimmed = raw.trim();
        assert_eq!(trimmed, "custom.event.type");

        let empty = "    ";
        let filtered = Some(empty.to_string())
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(String::from);
        assert!(filtered.is_none());
    }

    #[tokio::test]
    async fn requeue_nonexistent_event_fails() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("connect sqlite");
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .expect("create sys_events");

        let non_existent_id = Uuid::new_v4();
        let result = requeue_failed_event(&db, Uuid::new_v4(), non_existent_id, 0).await;
        assert!(result.is_err());
    }
}
