use crate::error::{Error, Result, http_error};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::HeaderMap,
};
use chrono::{DateTime, Utc};
use rustok_api::{
    Action, Permission, PortActor, PortContext, PortError, Resource, has_effective_permission,
};
use rustok_core::events::{ReliabilityLevel, TransactionalEventBus};
use rustok_outbox_ports::{
    DlqEvent, DlqFilter, DlqListRequest, DlqPage, DlqReplayAuthority, DlqReplayRequest,
    MAX_DLQ_PAGE_SIZE, SharedOutboxDlqPort,
};
use rustok_telemetry::metrics;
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

#[derive(Debug, Serialize, ToSchema)]
pub struct DlqEventItem {
    pub id: Uuid,
    pub event_type: String,
    pub schema_version: i16,
    pub retry_count: i32,
    pub replay_generation: i64,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
}

impl From<DlqEvent> for DlqEventItem {
    fn from(event: DlqEvent) -> Self {
        Self {
            id: event.id,
            event_type: event.event_type,
            schema_version: event.schema_version,
            retry_count: event.retry_count,
            replay_generation: event.replay_generation,
            last_error: event.last_error,
            created_at: event.created_at,
        }
    }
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
    let limit = query.limit.clamp(1, MAX_DLQ_PAGE_SIZE);

    let query_started_at = Instant::now();
    let page = load_dlq_page(
        &ctx,
        tenant.id,
        _user.0.user.id,
        DlqFilter {
            event_type: query.event_type,
            created_after: query.created_after,
            limit,
        },
    )
    .await
    .map_err(|error| http_error(rustok_web::port_error_to_http_error(error)))?;
    let total = page.total;
    let items = page
        .items
        .into_iter()
        .map(DlqEventItem::from)
        .collect::<Vec<_>>();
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

    Ok(Json(DlqListResponse { total, items }))
}

type SelectedDlq = SharedOutboxDlqPort<DatabaseTransaction>;

fn require_dlq_provider(ctx: &ServerRuntimeContext) -> std::result::Result<SelectedDlq, PortError> {
    ctx.shared_get::<SelectedDlq>().ok_or_else(|| {
        PortError::unavailable(
            "outbox.dlq_provider_unavailable",
            "DLQ owner is not selected",
        )
    })
}

fn dlq_context(tenant: Uuid, actor: Uuid) -> PortContext {
    PortContext::new(
        tenant.to_string(),
        PortActor::user(actor.to_string()),
        "und",
        Uuid::new_v4().to_string(),
    )
    .with_deadline(std::time::Duration::from_secs(30))
}

async fn load_dlq_page(
    ctx: &ServerRuntimeContext,
    tenant_id: Uuid,
    actor_id: Uuid,
    filter: DlqFilter,
) -> std::result::Result<DlqPage, PortError> {
    let request = DlqListRequest {
        tenant_id,
        filter: filter.normalized(),
    };
    let context = dlq_context(tenant_id, actor_id);
    request.validate(&context)?;
    let selected = require_dlq_provider(ctx)?;
    let page = selected
        .list_failed_events(context, request.clone())
        .await?;
    page.validate(&request)?;
    Ok(page)
}

async fn replay_dlq(
    ctx: &ServerRuntimeContext,
    command: DlqReplayRequest,
    authority: &dyn DlqReplayAuthority<Transaction = DatabaseTransaction>,
) -> std::result::Result<(), PortError> {
    let context = dlq_context(command.tenant_id, command.actor_id)
        .with_idempotency_key(command.idempotency_key.to_string());
    command.validate(&context)?;
    let selected = require_dlq_provider(ctx)?;
    let receipt = selected.replay_dlq(context, command, authority).await?;
    receipt.validate(&command)
}

#[derive(Debug, Deserialize)]
pub struct DlqReplayQuery {
    pub replay_generation: i64,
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
    let authority = LiveReplayAuthority {
        provider: &provider,
        context: &context,
    };
    replay_dlq(
        ctx,
        DlqReplayRequest {
            tenant_id: tenant.id,
            actor_id: user.user.id,
            client_id: user.client_id,
            event_id: id,
            idempotency_key: key,
            generation: query.replay_generation,
        },
        &authority,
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

struct LiveReplayAuthority<'a> {
    provider: &'a ServerAuthAdminMutationProvider,
    context: &'a AuthAdminMutationContext,
}

#[async_trait::async_trait]
impl DlqReplayAuthority for LiveReplayAuthority<'_> {
    type Transaction = DatabaseTransaction;
    async fn prepare(&self, command: &DlqReplayRequest) -> std::result::Result<(), PortError> {
        if command.tenant_id != self.context.tenant_id || command.actor_id != self.context.actor_id
        {
            return Err(operator_error(AuthAdminMutationError::Unauthorized));
        }
        let evidence = credential_for_admin(self.context)
            .map_err(operator_error)?
            .ok_or_else(|| operator_error(AuthAdminMutationError::Unauthorized))?;
        if evidence.oauth.as_ref().map(|oauth| oauth.client_id) != command.client_id {
            return Err(operator_error(AuthAdminMutationError::Unauthorized));
        }
        self.provider
            .prepare_operator_authority()
            .await
            .map_err(operator_error)
    }

    async fn lock(
        &self,
        txn: &DatabaseTransaction,
    ) -> std::result::Result<DateTime<Utc>, PortError> {
        self.provider
            .lock_operator_authority(
                txn,
                self.context,
                &Permission::new(Resource::Logs, Action::Manage),
            )
            .await
            .map_err(operator_error)
    }

    async fn check(
        &self,
        txn: &DatabaseTransaction,
        deadline: DateTime<Utc>,
    ) -> std::result::Result<(), PortError> {
        self.provider
            .ensure_operator_authority(
                txn,
                self.context,
                &Permission::new(Resource::Logs, Action::Manage),
                deadline,
            )
            .await
            .map_err(operator_error)
    }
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
        OutboxRelay, OutboxTransport,
        entity::{self, SysEventStatus},
    };
    use sea_orm::{ActiveModelTrait, DatabaseConnection, DbBackend, EntityTrait, Set};
    use std::sync::Arc;
    use uuid::Uuid;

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

    #[tokio::test]
    async fn dlq_page_snapshot_preserves_tenant_scope_and_filtered_total() {
        use rustok_outbox::SysEventsMigration;
        use sea_orm::Database;
        use sea_orm_migration::{MigrationTrait, SchemaManager};

        let db = Database::connect("sqlite::memory:").await.unwrap();
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        let tenant_id = Uuid::new_v4();
        let other_tenant_id = Uuid::new_v4();
        for (tenant, event_type) in [
            (tenant_id, "fixture.failed"),
            (tenant_id, "fixture.failed"),
            (tenant_id, "fixture.other"),
            (other_tenant_id, "fixture.failed"),
        ] {
            seed_failed_event(
                &db,
                Some(tenant),
                event_type,
                serde_json::json!({"tenant_id": tenant}),
            )
            .await;
        }

        let ctx = super::ServerRuntimeContext::new(db.clone(), Default::default());
        crate::services::event_transport_factory::select_outbox_dlq(&ctx, true);
        let result = super::load_dlq_page(
            &ctx,
            tenant_id,
            Uuid::new_v4(),
            super::DlqFilter {
                event_type: Some("fixture.failed".into()),
                created_after: None,
                limit: 1,
            },
        )
        .await
        .unwrap();
        assert_eq!(result.total, 2);
        assert_eq!(result.items.len(), 1);
        assert_eq!(result.items[0].event_type, "fixture.failed");
        assert_eq!(result.items[0].replay_generation, 0);
    }

    struct ForeignDlq;
    #[async_trait::async_trait]
    impl rustok_outbox_ports::OutboxDlqPort for ForeignDlq {
        type Transaction = sea_orm::DatabaseTransaction;
        async fn list_failed_events(
            &self,
            _: super::PortContext,
            mut request: super::DlqListRequest,
        ) -> std::result::Result<super::DlqPage, super::PortError> {
            request.tenant_id = Uuid::new_v4();
            Ok(super::DlqPage {
                request,
                total: 0,
                items: Vec::new(),
            })
        }
        async fn replay_dlq(
            &self,
            _: super::PortContext,
            mut command: super::DlqReplayRequest,
            _: &dyn super::DlqReplayAuthority<Transaction = Self::Transaction>,
        ) -> std::result::Result<rustok_outbox_ports::DlqReplayReceipt, super::PortError> {
            command.event_id = Uuid::new_v4();
            Ok(rustok_outbox_ports::DlqReplayReceipt {
                command,
                requeued_generation: command.generation + 1,
            })
        }
    }

    struct NeverAuthority;
    #[async_trait::async_trait]
    impl super::DlqReplayAuthority for NeverAuthority {
        type Transaction = sea_orm::DatabaseTransaction;
        async fn prepare(
            &self,
            _: &super::DlqReplayRequest,
        ) -> std::result::Result<(), super::PortError> {
            panic!("no native fallback")
        }
        async fn lock(
            &self,
            _: &Self::Transaction,
        ) -> std::result::Result<chrono::DateTime<Utc>, super::PortError> {
            panic!("no native fallback")
        }
        async fn check(
            &self,
            _: &Self::Transaction,
            _: chrono::DateTime<Utc>,
        ) -> std::result::Result<(), super::PortError> {
            panic!("no native fallback")
        }
    }

    #[tokio::test]
    async fn dlq_withdrawal_and_substituted_empty_page_never_fall_back() {
        let ctx =
            super::ServerRuntimeContext::new(DatabaseConnection::default(), Default::default());
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let filter = super::DlqFilter {
            event_type: None,
            created_after: None,
            limit: 25,
        };
        let error = super::load_dlq_page(&ctx, tenant, actor, filter.clone())
            .await
            .unwrap_err();
        assert_eq!(error.code, "outbox.dlq_provider_unavailable");
        let selected: super::SelectedDlq = Arc::new(ForeignDlq);
        ctx.shared_insert(selected);
        let error = super::load_dlq_page(&ctx, tenant, actor, filter.clone())
            .await
            .unwrap_err();
        assert_eq!(error.code, "outbox.dlq_page_mismatch");
        let command = super::DlqReplayRequest {
            tenant_id: tenant,
            actor_id: actor,
            client_id: None,
            event_id: Uuid::new_v4(),
            idempotency_key: Uuid::new_v4(),
            generation: 0,
        };
        assert_eq!(
            super::replay_dlq(&ctx, command, &NeverAuthority)
                .await
                .unwrap_err()
                .code,
            "outbox.dlq_replay_receipt_mismatch"
        );

        crate::services::event_transport_factory::select_outbox_dlq(&ctx, false);
        assert_eq!(
            super::load_dlq_page(&ctx, tenant, actor, filter)
                .await
                .unwrap_err()
                .code,
            "outbox.dlq_provider_unavailable"
        );
    }

    #[test]
    fn dlq_replay_permission_is_manage_not_read() {
        assert_ne!(
            Permission::new(Resource::Logs, Action::Manage),
            Permission::LOGS_READ
        );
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
        crate::services::event_transport_factory::select_outbox_dlq(&runtime, true);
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
            super::replay_dlq(
                &runtime,
                super::DlqReplayRequest {
                    tenant_id: tenant.id,
                    actor_id: actor.id,
                    client_id: None,
                    event_id: id,
                    idempotency_key: key,
                    generation: 0,
                },
                &super::LiveReplayAuthority {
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
            let error = super::replay_dlq(
                &runtime,
                super::DlqReplayRequest {
                    tenant_id: tenant.id,
                    actor_id: actor.id,
                    client_id: None,
                    event_id: id,
                    idempotency_key: key,
                    generation: 0,
                },
                &super::LiveReplayAuthority {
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
}
