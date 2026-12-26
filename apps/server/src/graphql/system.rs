use async_graphql::{Context, FieldError, Object, Result, SimpleObject};
use chrono::{DateTime, Duration, Utc};
use rustok_api::{HostAuthority, Permission, graphql::GraphQLError, has_effective_permission};
use sea_orm::{
    ColumnTrait, Condition, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter,
};
use std::fmt::Display;
use uuid::Uuid;

use crate::context::{AuthContext, TenantContext};
use crate::services::server_runtime_context::ServerRuntimeContext;

use crate::models::_entities::sessions::{Column as SessionCol, Entity as SessionEntity};

// ── Output types ──────────────────────────────────────────────────────────────

#[derive(SimpleObject, Clone, Debug)]
pub struct ComponentHealth {
    pub name: String,
    pub status: String,
    pub message: Option<String>,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct SystemHealthSummary {
    pub overall: String,
    pub components: Vec<ComponentHealth>,
    pub checked_at: DateTime<Utc>,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct SessionStats {
    pub tenant_id: Uuid,
    pub active_sessions: i64,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct CacheHealthPayload {
    pub redis_configured: bool,
    pub redis_healthy: bool,
    pub redis_error: Option<String>,
    pub backend: String,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct CacheDeploymentStatusPayload {
    pub backend: String,
    pub source: String,
    pub restart_required: bool,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct EventsStatusPayload {
    pub configured_profile: String,
    pub iggy_mode: String,
    pub relay_interval_ms: u64,
    pub dlq_enabled: bool,
    pub max_attempts: i32,
    pub pending_events: Option<i64>,
    pub dlq_events: Option<i64>,
    pub available_transports: Vec<String>,
}

fn require_permission<'a>(
    ctx: &'a Context<'_>,
    permission: &Permission,
    message: &str,
) -> Result<&'a AuthContext> {
    let auth = ctx
        .data::<AuthContext>()
        .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
    if !has_effective_permission(&auth.permissions, permission) {
        return Err(<FieldError as GraphQLError>::permission_denied(message));
    }
    Ok(auth)
}

/// Authority for the cache diagnostics surface.
///
/// Cache health is part of the tenant cache-administration surface: a tenant
/// administrator holding `settings:read` may read it, and a host operator with host
/// read authority may read it. The rule itself is owned by
/// [`rustok_api::authorizes_host_or_permission`] and is evaluated identically by the
/// native cache-admin server functions, so the GraphQL and SSR transports cannot
/// drift apart again. Cache health carries no tenant data, so no tenant scope is
/// consulted here; the settings category itself is tenant-scoped.
fn require_cache_read_authority(ctx: &Context<'_>) -> Result<()> {
    let auth = ctx.data_opt::<AuthContext>();
    if rustok_api::authorizes_host_or_permission(
        auth,
        &Permission::SETTINGS_READ,
        HostAuthority::Read,
    ) {
        return Ok(());
    }

    Err(<FieldError as GraphQLError>::permission_denied(
        "cache diagnostics require settings:read or host-global authority",
    ))
}

fn require_host_authority(_ctx: &Context<'_>, required: HostAuthority) -> Result<()> {
    if crate::host_authority::current_host_authority()
        .filter(|authority| authority.allows(required))
        .is_some()
    {
        return Ok(());
    }

    Err(<FieldError as GraphQLError>::permission_denied(
        "host-global authority required",
    ))
}

fn graphql_system_internal_error(message: &'static str, _error: impl Display) -> FieldError {
    tracing::error!(
        error_code = "graphql_system_query_failed",
        operation = message,
        "GraphQL system query failed"
    );
    <FieldError as GraphQLError>::internal_error(message)
}

/// Build the same active-session predicate used by the authentication lifecycle.
/// Legacy rows without an explicit absolute deadline are bounded by their original
/// creation time, and future-created rows are never counted as active.
fn active_sessions_query(
    tenant_id: Uuid,
    now: DateTime<Utc>,
) -> Result<sea_orm::Select<SessionEntity>> {
    let original_cutoff = now
        .checked_sub_signed(Duration::days(
            crate::models::sessions::SESSION_ABSOLUTE_LIFETIME_DAYS,
        ))
        .ok_or_else(|| {
            graphql_system_internal_error(
                "Unable to calculate active session cutoff",
                "timestamp out of range",
            )
        })?;

    Ok(SessionEntity::find()
        .filter(SessionCol::TenantId.eq(tenant_id))
        .filter(SessionCol::RevokedAt.is_null())
        .filter(SessionCol::CreatedAt.gt(original_cutoff))
        .filter(SessionCol::CreatedAt.lte(now))
        .filter(SessionCol::ExpiresAt.gt(now))
        .filter(
            Condition::any()
                .add(SessionCol::AbsoluteExpiresAt.gt(now))
                .add(SessionCol::AbsoluteExpiresAt.is_null()),
        ))
}

/// An initialized EventRuntime with no Iggy connector is explicitly inactive.
/// Only before runtime initialization do we fall back to the deployment setting.
fn resolved_iggy_mode(
    runtime_mode: Option<Option<&rustok_events_module::IggyMode>>,
    configured_mode: &rustok_events_module::IggyMode,
) -> String {
    match runtime_mode {
        Some(Some(mode)) => mode.to_string(),
        Some(None) => "inactive".to_string(),
        None => configured_mode.to_string(),
    }
}

// ── Query ─────────────────────────────────────────────────────────────────────

#[derive(Default)]
pub struct SystemQuery;

#[Object]
impl SystemQuery {
    /// Detailed system health is a host-operator diagnostic surface. Public
    /// liveness/readiness checks must use the dedicated HTTP health endpoints.
    async fn system_health(&self, ctx: &Context<'_>) -> Result<SystemHealthSummary> {
        require_host_authority(ctx, HostAuthority::Read)?;
        let db = ctx.data::<DatabaseConnection>()?;
        let mut components = Vec::new();
        let mut overall = "ok";

        let db_ok = sea_orm::ConnectionTrait::execute_unprepared(db, "SELECT 1")
            .await
            .is_ok();
        components.push(ComponentHealth {
            name: "database".into(),
            status: if db_ok { "ok" } else { "unhealthy" }.into(),
            message: if db_ok {
                None
            } else {
                Some("Database ping failed".into())
            },
        });
        if !db_ok {
            overall = "unhealthy";
        }

        let runtime_ctx = ctx.data::<ServerRuntimeContext>()?;
        if !runtime_ctx.settings().runtime.is_registry_only() {
            let health =
                crate::services::storage_health_probe::check_storage_backend(runtime_ctx).await;
            if health.is_err() && overall == "ok" {
                overall = "degraded";
            }
            components.push(ComponentHealth {
                name: "storage".into(),
                status: if health.is_ok() { "ok" } else { "degraded" }.into(),
                message: health.err(),
            });
        }

        Ok(SystemHealthSummary {
            overall: overall.into(),
            components,
            checked_at: Utc::now(),
        })
    }

    /// Cache topology and backend failures are host-operator diagnostics.
    async fn cache_health(&self, ctx: &Context<'_>) -> Result<CacheHealthPayload> {
        use rustok_cache::CacheService;

        require_cache_read_authority(ctx)?;
        let runtime_ctx = ctx.data::<ServerRuntimeContext>()?;

        let Some(cache) = runtime_ctx.shared_get::<CacheService>() else {
            return Ok(CacheHealthPayload {
                redis_configured: false,
                redis_healthy: false,
                redis_error: None,
                backend: "none".to_string(),
            });
        };

        let report = cache.health().await;
        let backend = report.backend_name().to_string();

        Ok(CacheHealthPayload {
            redis_configured: report.redis_configured,
            redis_healthy: report.redis_healthy,
            redis_error: report.redis_error,
            backend,
        })
    }

    /// Credential-free Cache deployment observed by the serving process.
    async fn cache_deployment_status(
        &self,
        ctx: &Context<'_>,
    ) -> Result<CacheDeploymentStatusPayload> {
        let auth = require_permission(
            ctx,
            &Permission::SETTINGS_READ,
            "cache deployment status requires settings:read",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        super::settings::require_tenant_settings_scope(auth, tenant.id)?;
        if !tenant.matches_actor(auth) {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "Settings access is denied",
            ));
        }

        let runtime = ctx.data::<ServerRuntimeContext>()?;
        let cache = runtime
            .shared_get::<rustok_cache::CacheService>()
            .ok_or_else(|| {
                <FieldError as GraphQLError>::internal_error(
                    "Cache deployment status is unavailable",
                )
            })?;
        let status = cache.deployment_status();
        Ok(CacheDeploymentStatusPayload {
            backend: status.backend.as_str().to_string(),
            source: status.source.as_str().to_string(),
            restart_required: status.restart_required,
        })
    }

    /// Event transport topology and all-tenant queue counts require host read authority.
    async fn events_status(&self, ctx: &Context<'_>) -> Result<EventsStatusPayload> {
        require_host_authority(ctx, HostAuthority::Read)?;
        let runtime_ctx = ctx.data::<ServerRuntimeContext>()?;
        let ev = &runtime_ctx.settings().events;

        let event_runtime = runtime_ctx
            .shared_get::<std::sync::Arc<crate::services::event_transport_factory::EventRuntime>>();
        let active_profile = event_runtime
            .as_ref()
            .map(|runtime| runtime.delivery_profile)
            .unwrap_or(ev.delivery_profile);
        let iggy_mode = resolved_iggy_mode(
            event_runtime
                .as_ref()
                .map(|runtime| runtime.iggy_mode.as_ref()),
            &ev.iggy.mode,
        );

        let (pending_events, dlq_events) = match event_runtime
            .as_ref()
            .and_then(|runtime| runtime.outbox_queue_observer(runtime_ctx.db()))
        {
            Some(observer) => {
                let queue = observer.counts().await.map_err(|error| {
                    graphql_system_internal_error("Unable to read Outbox queue status", error)
                })?;
                (Some(queue.pending_count), Some(queue.failed_count))
            }
            None => (None, None),
        };

        Ok(EventsStatusPayload {
            configured_profile: active_profile.as_str().to_string(),
            iggy_mode,
            relay_interval_ms: ev.relay_interval_ms,
            dlq_enabled: ev.dlq.enabled,
            max_attempts: ev.relay_retry_policy.max_attempts,
            pending_events,
            dlq_events,
            available_transports: vec!["outbox".to_string(), "iggy".to_string()],
        })
    }

    /// Active session count is tenant-bound and requires user read authority.
    async fn session_stats(&self, ctx: &Context<'_>, tenant_id: Uuid) -> Result<SessionStats> {
        let auth = require_permission(
            ctx,
            &Permission::USERS_READ,
            "users:read required to inspect session statistics",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        if auth.tenant_id != tenant.id || tenant_id != tenant.id {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "session statistics are restricted to the current tenant",
            ));
        }

        let db = ctx.data::<DatabaseConnection>()?;
        let now = rustok_auth::application_clock::verified_now(db)
            .await
            .map_err(|error| {
                graphql_system_internal_error("Unable to resolve active session clock", error)
            })?;
        let active_sessions = active_sessions_query(tenant.id, now)?
            .count(db)
            .await
            .map_err(|error| {
                graphql_system_internal_error("Unable to read active session count", error)
            })? as i64;

        Ok(SessionStats {
            tenant_id: tenant.id,
            active_sessions,
        })
    }
}

#[cfg(test)]
mod tests {
    use async_graphql::{EmptyMutation, EmptySubscription, Schema, Value};
    use chrono::Utc;
    use rustok_api::{Permission, has_effective_permission};
    use uuid::Uuid;

    #[tokio::test]
    async fn host_global_system_queries_require_host_authority() {
        let schema = Schema::build(super::SystemQuery, EmptyMutation, EmptySubscription).finish();
        for query in [
            "{ systemHealth { overall } }",
            "{ eventsStatus { pendingEvents } }",
        ] {
            let response = schema.execute(query).await;
            assert_eq!(response.errors.len(), 1, "{query}: {response:?}");
            let error = &response.errors[0];
            assert_eq!(error.message, "host-global authority required");
            assert_eq!(
                error.extensions.as_ref().and_then(|ext| ext.get("code")),
                Some(&Value::String("PERMISSION_DENIED".into())),
            );
        }
    }

    #[tokio::test]
    async fn events_status_does_not_read_outbox_before_runtime_admission() {
        use crate::common::settings::RustokSettings;
        use crate::services::server_runtime_context::ServerRuntimeContext;
        use rustok_api::HostAuthorityContext;

        // A registered bootstrap writer and an Outbox default do not prove
        // that Events selected Outbox. This database has no Outbox schema.
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let runtime = ServerRuntimeContext::new(db, RustokSettings::default());
        runtime.shared_insert::<std::sync::Arc<dyn rustok_core::events::EventTransport>>(
            std::sync::Arc::new(rustok_outbox::OutboxTransport::new(runtime.db_clone())),
        );
        let schema = Schema::build(super::SystemQuery, EmptyMutation, EmptySubscription)
            .data(runtime)
            .finish();
        let authority = HostAuthorityContext::read(Uuid::new_v4()).unwrap();
        let response = crate::host_authority::with_host_authority_scope(
            Some(authority),
            schema.execute("{ eventsStatus { availableTransports pendingEvents dlqEvents } }"),
        )
        .await;
        assert!(response.errors.is_empty(), "{response:?}");
        assert_eq!(
            response.data.into_json().unwrap(),
            serde_json::json!({
                "eventsStatus": {
                    "availableTransports": ["outbox", "iggy"],
                    "pendingEvents": null,
                    "dlqEvents": null
                }
            })
        );
    }

    #[tokio::test]
    async fn system_health_reports_missing_storage_and_observes_live_runtime_registration() {
        use crate::common::settings::RustokSettings;
        use crate::services::server_runtime_context::ServerRuntimeContext;
        use rustok_api::HostAuthorityContext;
        use rustok_storage::{LocalStorageConfig, StorageRuntime};

        let db = sea_orm::Database::connect("sqlite::memory:")
            .await
            .expect("test database");
        let runtime = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        let schema = Schema::build(super::SystemQuery, EmptyMutation, EmptySubscription)
            .data(db)
            .data(runtime.clone())
            .finish();
        let authority = HostAuthorityContext::read(Uuid::new_v4()).expect("host actor");
        let query = "{ systemHealth { overall components { name status message } } }";

        let response = crate::host_authority::with_host_authority_scope(
            Some(authority),
            schema.execute(query),
        )
        .await;
        assert!(response.errors.is_empty(), "{response:?}");
        let data = response.data.into_json().expect("health response");
        let health = &data["systemHealth"];
        assert_eq!(health["overall"], "degraded");
        let storage = health["components"]
            .as_array()
            .expect("components")
            .iter()
            .find(|component| component["name"] == "storage")
            .expect("storage component");
        assert_eq!(storage["status"], "degraded");
        assert_eq!(storage["message"], "storage runtime is not configured");

        let directory = tempfile::tempdir().expect("storage directory");
        let storage = StorageRuntime::local(&LocalStorageConfig {
            base_dir: directory.path().display().to_string(),
            base_url: String::new(),
            fsync: false,
        })
        .expect("local storage");
        runtime.shared_insert(storage);

        // The same schema must use the live runtime, not an earlier schema
        // snapshot that did not contain a storage capability.
        let response = crate::host_authority::with_host_authority_scope(
            Some(authority),
            schema.execute(query),
        )
        .await;
        assert!(response.errors.is_empty(), "{response:?}");
        let data = response.data.into_json().expect("health response");
        let health = &data["systemHealth"];
        assert_eq!(health["overall"], "ok");
        let storage = health["components"]
            .as_array()
            .expect("components")
            .iter()
            .find(|component| component["name"] == "storage")
            .expect("storage component");
        assert_eq!(storage["status"], "ok");
        assert!(storage["message"].is_null());
    }

    #[test]
    fn tenant_manage_permission_still_satisfies_tenant_session_read() {
        assert!(has_effective_permission(
            &[Permission::USERS_MANAGE],
            &Permission::USERS_READ,
        ));
    }

    #[test]
    fn active_session_stats_query_uses_authentication_expiry_fences() {
        use sea_orm::{DbBackend, QueryTrait};

        let statement = super::active_sessions_query(Uuid::new_v4(), Utc::now())
            .expect("active-session query should be buildable")
            .build(DbBackend::Sqlite);
        let sql = statement.sql.to_ascii_lowercase();

        for column in [
            "tenant_id",
            "revoked_at",
            "created_at",
            "expires_at",
            "absolute_expires_at",
        ] {
            assert!(sql.contains(column), "query is missing {column}: {sql}");
        }
        assert!(
            sql.matches("created_at").count() >= 2,
            "the query must enforce both the 90-day creation cutoff and no-future-creation fence: {sql}"
        );
    }

    #[test]
    fn events_status_distinguishes_active_and_configured_iggy_modes() {
        use rustok_events_module::IggyMode;

        let configured = IggyMode::Bundled;
        let active = IggyMode::External;

        assert_eq!(
            super::resolved_iggy_mode(None, &configured),
            configured.to_string(),
            "before runtime initialization, report the deployment setting"
        );
        assert_eq!(
            super::resolved_iggy_mode(Some(None), &configured),
            "inactive",
            "an initialized Outbox runtime has no active Iggy connector"
        );
        assert_eq!(
            super::resolved_iggy_mode(Some(Some(&active)), &configured),
            active.to_string(),
            "once initialized, report the actual runtime connector mode"
        );
    }
}
