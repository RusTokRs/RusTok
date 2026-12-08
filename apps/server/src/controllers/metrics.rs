use axum::{
    extract::State,
    http::{StatusCode, header::CONTENT_TYPE},
    response::{IntoResponse, Response},
    routing::get,
};

use crate::common::settings::EmailProvider;
use crate::error::Result;
use crate::services::app_lifecycle::{
    RuntimeWorkerLifecycleState, StopHandle, runtime_worker_snapshots,
};
use crate::services::event_delivery_settings_service::EventDeliverySettingsService;
use crate::services::event_transport_factory::{
    EventRuntime, OutboxRelaySupervisorMetricsSnapshot, outbox_relay_supervisor_metrics_snapshot,
};
use crate::services::outbox_retention_worker::{
    outbox_retention_supervisor_metrics_snapshot, owner_receipt_retention_failure_total,
};
use chrono::Utc;
use rustok_api::HostAuthorityContext;
use rustok_outbox::RelayMetricsSnapshot;
use rustok_outbox::entity::{Column as SysEventsColumn, Entity as SysEventsEntity, SysEventStatus};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DbBackend, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder,
    Statement,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::middleware::locale::{TenantLocaleCacheStats, tenant_locale_cache_stats};
use crate::middleware::rate_limit::RateLimitNamespace;
use crate::middleware::tenant::{TenantCacheStats, tenant_cache_stats};
use crate::services::auth_lifecycle::AuthLifecycleService;
use crate::services::email::{EmailDeliveryMetricsSnapshot, email_delivery_metrics_snapshot};
use crate::services::rbac_consistency::load_rbac_consistency_stats;
use crate::services::rbac_service::{RbacResolverMetricsSnapshot, RbacService};
use crate::services::runtime_guardrails::{
    RuntimeGuardrailSnapshot, collect_runtime_guardrail_snapshot,
};
use crate::services::server_runtime_context::ServerRuntimeContext;
use rustok_cache::CacheService;
use rustok_telemetry::{
    MetricsHandle,
    metrics::{EVENT_BUS_QUEUE_DEPTH, update_queue_depth},
};
use tracing::warn;

static OUTBOX_QUEUE_DEPTH_SCRAPE: Mutex<()> = Mutex::new(());
static RBAC_CONSISTENCY_QUERY_FAILURES_TOTAL: AtomicU64 = AtomicU64::new(0);
static RBAC_CONSISTENCY_QUERY_LATENCY_MS_TOTAL: AtomicU64 = AtomicU64::new(0);
static RBAC_CONSISTENCY_QUERY_LATENCY_SAMPLES: AtomicU64 = AtomicU64::new(0);

/// GET /metrics - Prometheus metrics endpoint
/// Requires host-global read authority; configure the scraper to send x-rustok-host-token.
#[utoipa::path(
    get,
    path = "/metrics",
    tag = "observability",
    security(("host_authority" = [])),
    responses(
        (status = 200, description = "Prometheus metrics in text format", content_type = "text/plain"),
        (status = 403, description = "Host read authority is required"),
        (status = 503, description = "Metrics collection disabled")
    )
)]
pub async fn metrics(
    State(ctx): State<ServerRuntimeContext>,
    _authority: HostAuthorityContext,
) -> Result<Response> {
    tracing::debug!("metrics::metrics entry");
    match rustok_telemetry::metrics_handle() {
        Some(handle) => {
            sync_rate_limit_metrics(&ctx).await;
            let outbox = collect_outbox_metrics(&ctx).await;
            let mut payload = render_registry_with_outbox_depth(&handle, outbox.backlog_size);
            payload.push('\n');
            payload.push_str(&render_cache_service_metrics(&ctx).await);
            payload.push_str(&render_tenant_cache_metrics(&ctx).await);
            payload.push_str(&render_tenant_activity_metrics(&ctx).await);
            payload.push_str(&render_tenant_locale_cache_metrics(&ctx).await);
            payload.push_str(&outbox.payload);
            payload.push_str(&render_runtime_worker_metrics(&ctx));
            payload.push_str(&render_email_backend_metrics(&ctx));
            payload.push_str(&render_auth_lifecycle_metrics());
            payload.push_str(&render_rbac_metrics(&ctx).await);
            if ctx.settings().features.search_indexing {
                payload.push_str(&render_search_metrics(&ctx).await);
            }
            payload.push_str(&render_runtime_guardrail_metrics(&ctx).await);
            payload.push_str(&render_jwt_operational_metrics(&ctx).await);

            Ok((
                StatusCode::OK,
                [(CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8")],
                payload,
            )
                .into_response())
        }
        None => Ok((
            StatusCode::SERVICE_UNAVAILABLE,
            [(CONTENT_TYPE, "text/plain; charset=utf-8")],
            "metrics disabled",
        )
            .into_response()),
    }
}

pub fn router() -> crate::routes::ServerRouter {
    axum::Router::new()
        .route("/metrics", get(metrics))
        .route("/metrics/", get(metrics))
}

async fn render_jwt_operational_metrics(ctx: &ServerRuntimeContext) -> String {
    let Some(metrics) = ctx.shared_get::<rustok_auth::JwtOperationalMetrics>() else {
        return "# TYPE rustok_auth_jwt_collection_status gauge\nrustok_auth_jwt_collection_status 0\n".to_string();
    };
    let cluster = match tokio::time::timeout(
        std::time::Duration::from_secs(2),
        metrics.cluster_snapshot(),
    )
    .await
    {
        Ok(Ok(snapshot)) => Some(snapshot),
        Ok(Err(_)) | Err(_) => {
            warn!("failed to collect JWT operational metrics");
            None
        }
    };
    metrics.render(cluster.as_ref())
}

async fn sync_rate_limit_metrics(ctx: &ServerRuntimeContext) {
    // A slow backend observation for one namespace must not prevent the
    // scrape from starting other independently configured observations.
    futures_util::future::join_all(RateLimitNamespace::ALL.into_iter().map(
        |namespace| async move {
            if let Some(limiter) = namespace.resolve(ctx)
                && limiter.sync_runtime_metrics().await.is_err()
            {
                warn!(
                    namespace = namespace.as_str(),
                    "failed to sync rate-limit metrics"
                );
            }
        },
    ))
    .await;
}

async fn render_cache_service_metrics(ctx: &ServerRuntimeContext) -> String {
    match ctx.shared_get::<CacheService>() {
        Some(cache) => cache.prometheus_metrics().await,
        None => String::from(
            "rustok_cache_redis_configured 0\n\
rustok_cache_redis_healthy 0\n\
rustok_cache_metrics_enabled 0\n\
rustok_cache_in_flight_loads 0\n",
        ),
    }
}

async fn render_tenant_cache_metrics(ctx: &ServerRuntimeContext) -> String {
    format_tenant_cache_metrics(tenant_cache_stats(ctx).await)
}

fn format_tenant_cache_metrics(stats: TenantCacheStats) -> String {
    format!(
        "rustok_tenant_cache_hits {hits}\n\
rustok_tenant_cache_misses {misses}\n\
rustok_tenant_cache_evictions {evictions}\n\
rustok_tenant_cache_entries {entries}\n\
rustok_tenant_cache_negative_hits {negative_hits}\n\
rustok_tenant_cache_negative_misses {negative_misses}\n\
rustok_tenant_cache_negative_evictions {negative_evictions}\n\
rustok_tenant_cache_negative_entries {negative_entries}\n\
rustok_tenant_cache_negative_inserts {negative_inserts}\n\
rustok_tenant_cache_coalesced_requests {coalesced_requests}\n\
rustok_tenant_invalidation_listener_status {invalidation_listener_status}\n",
        hits = stats.hits,
        misses = stats.misses,
        evictions = stats.evictions,
        entries = stats.entries,
        negative_hits = stats.negative_hits,
        negative_misses = stats.negative_misses,
        negative_evictions = stats.negative_evictions,
        negative_entries = stats.negative_entries,
        negative_inserts = stats.negative_inserts,
        coalesced_requests = stats.coalesced_requests,
        invalidation_listener_status = stats.invalidation_listener_status,
    )
}

async fn render_tenant_locale_cache_metrics(ctx: &ServerRuntimeContext) -> String {
    format_tenant_locale_cache_metrics(tenant_locale_cache_stats(ctx).await)
}

fn format_tenant_locale_cache_metrics(stats: TenantLocaleCacheStats) -> String {
    format!(
        "rustok_tenant_locale_cache_hits_total {hits}\n\
rustok_tenant_locale_cache_misses_total {misses}\n\
rustok_tenant_locale_db_queries_total {db_queries}\n\
rustok_tenant_locale_cache_invalidations_total {invalidations}\n\
rustok_tenant_locale_cache_entries {entries}\n",
        hits = stats.hits,
        misses = stats.misses,
        db_queries = stats.db_queries,
        invalidations = stats.invalidations,
        entries = stats.entries,
    )
}

async fn render_tenant_activity_metrics(ctx: &ServerRuntimeContext) -> String {
    // A tenant can change state between two independent count statements.
    // Sample both counters in the same database statement snapshot.
    let stmt = Statement::from_string(
        ctx.db().get_database_backend(),
        "SELECT COUNT(CASE WHEN is_active = TRUE THEN 1 END) AS active_total, \
         COUNT(CASE WHEN is_active = FALSE THEN 1 END) AS inactive_total FROM tenants",
    );
    let counts = ctx
        .db()
        .query_one_raw(stmt)
        .await
        .ok()
        .flatten()
        .and_then(|row| {
            let active = row.try_get::<i64>("", "active_total").ok()?;
            let inactive = row.try_get::<i64>("", "inactive_total").ok()?;
            Some((u64::try_from(active).ok()?, u64::try_from(inactive).ok()?))
        });
    let Some((active_total, inactive_total)) = counts else {
        warn!("failed to collect tenant activity metrics");
        return "rustok_tenant_activity_metrics_collection_status 0\nrustok_tenant_active_total NaN\nrustok_tenant_inactive_total NaN\nrustok_tenant_total NaN\n".to_string();
    };
    format_tenant_activity_metrics(active_total, inactive_total)
}

fn format_tenant_activity_metrics(active_total: u64, inactive_total: u64) -> String {
    format!(
        "rustok_tenant_activity_metrics_collection_status 1\nrustok_tenant_active_total {active_total}\nrustok_tenant_inactive_total {inactive_total}\nrustok_tenant_total {tenant_total}\n",
        tenant_total = active_total + inactive_total,
    )
}

async fn render_runtime_guardrail_metrics(ctx: &ServerRuntimeContext) -> String {
    let snapshot = collect_runtime_guardrail_snapshot(ctx).await;
    format_runtime_guardrail_metrics(&snapshot)
}

fn format_runtime_guardrail_metrics(snapshot: &RuntimeGuardrailSnapshot) -> String {
    let queue_depth = snapshot.event_bus.current_depth as i64;
    update_queue_depth("server_event_bus", queue_depth);
    let mut rate_limit_lines = String::new();
    for limiter in &snapshot.rate_limits {
        rate_limit_lines.push_str(&format!(
            "rustok_runtime_guardrail_rate_limit_backend_healthy{{namespace=\"{namespace}\",backend=\"{backend}\"}} {healthy}\n\
rustok_runtime_guardrail_rate_limit_state{{namespace=\"{namespace}\"}} {state}\n\
rustok_runtime_guardrail_rate_limit_total_entries{{namespace=\"{namespace}\"}} {total_entries}\n\
rustok_runtime_guardrail_rate_limit_active_clients{{namespace=\"{namespace}\"}} {active_clients}\n\
rustok_runtime_guardrail_rate_limit_config{{namespace=\"{namespace}\",setting=\"enabled\"}} {enabled}\n\
rustok_runtime_guardrail_rate_limit_config{{namespace=\"{namespace}\",setting=\"max_requests\"}} {max_requests}\n\
rustok_runtime_guardrail_rate_limit_config{{namespace=\"{namespace}\",setting=\"window_seconds\"}} {window_seconds}\n\
rustok_runtime_guardrail_rate_limit_config{{namespace=\"{namespace}\",setting=\"trusted_auth_dimensions\"}} {trusted_auth_dimensions}\n\
rustok_runtime_guardrail_rate_limit_config{{namespace=\"{namespace}\",setting=\"memory_warning_entries\"}} {memory_warning_entries}\n\
rustok_runtime_guardrail_rate_limit_config{{namespace=\"{namespace}\",setting=\"memory_critical_entries\"}} {memory_critical_entries}\n",
            namespace = limiter.namespace,
            backend = limiter.backend,
            healthy = if limiter.healthy { 1 } else { 0 },
            state = limiter.state.metric_value(),
            total_entries = limiter.total_entries,
            active_clients = limiter.active_clients,
            enabled = if limiter.policy.enabled { 1 } else { 0 },
            max_requests = limiter.policy.max_requests,
            window_seconds = limiter.policy.window_seconds,
            trusted_auth_dimensions = if limiter.policy.trusted_auth_dimensions {
                1
            } else {
                0
            },
            memory_warning_entries = limiter.policy.memory_warning_entries,
            memory_critical_entries = limiter.policy.memory_critical_entries,
        ));
    }

    let mut payload = format!(
        "rustok_runtime_guardrail_rollout_mode {rollout_mode}\n\
rustok_runtime_guardrail_observed_status {observed_status}\n\
rustok_runtime_guardrail_status {overall_status}\n\
rustok_runtime_guardrail_runtime_dependencies_enabled {runtime_dependencies_enabled}\n\
rustok_runtime_guardrail_host_mode{{mode=\"{host_mode}\"}} 1\n\
rustok_runtime_guardrail_event_transport_fallback_active {relay_fallback_active}\n\
rustok_runtime_guardrail_remote_executor_enabled {remote_executor_enabled}\n\
rustok_runtime_guardrail_remote_executor_token_configured {remote_executor_token_configured}\n\
rustok_runtime_guardrail_remote_executor_state {remote_executor_state}\n\
rustok_runtime_guardrail_remote_executor_active_claims {remote_executor_active_claims}\n\
rustok_runtime_guardrail_remote_executor_expired_claims {remote_executor_expired_claims}\n\
rustok_runtime_guardrail_remote_executor_config{{setting=\"lease_ttl_ms\"}} {remote_executor_lease_ttl_ms}\n\
rustok_runtime_guardrail_remote_executor_config{{setting=\"requeue_scan_interval_ms\"}} {remote_executor_requeue_scan_interval_ms}\n\
rustok_runtime_guardrail_event_backpressure_enabled {backpressure_enabled}\n\
rustok_runtime_guardrail_event_backpressure_state {backpressure_state}\n\
rustok_runtime_guardrail_event_backpressure_current_depth {current_depth}\n\
rustok_runtime_guardrail_event_backpressure_max_depth {max_depth}\n\
rustok_runtime_guardrail_event_backpressure_rejected_total {events_rejected}\n\
rustok_runtime_guardrail_event_backpressure_warning_total {warning_count}\n\
rustok_runtime_guardrail_event_backpressure_critical_total {critical_count}\n",
        rollout_mode = snapshot.rollout.metric_value(),
        observed_status = snapshot.observed_status.metric_value(),
        overall_status = snapshot.status.metric_value(),
        runtime_dependencies_enabled = if snapshot.runtime_dependencies_enabled {
            1
        } else {
            0
        },
        host_mode = snapshot.host_mode,
        relay_fallback_active = if snapshot.event_transport.relay_fallback_active {
            1
        } else {
            0
        },
        remote_executor_enabled = if snapshot.remote_executor.enabled {
            1
        } else {
            0
        },
        remote_executor_token_configured = if snapshot.remote_executor.token_configured {
            1
        } else {
            0
        },
        remote_executor_state = snapshot.remote_executor.state.metric_value(),
        remote_executor_active_claims = snapshot.remote_executor.active_claims,
        remote_executor_expired_claims = snapshot.remote_executor.expired_claims,
        remote_executor_lease_ttl_ms = snapshot.remote_executor.lease_ttl_ms,
        remote_executor_requeue_scan_interval_ms =
            snapshot.remote_executor.requeue_scan_interval_ms,
        backpressure_enabled = if snapshot.event_bus.backpressure_enabled {
            1
        } else {
            0
        },
        backpressure_state = snapshot.event_bus.state.metric_value(),
        current_depth = snapshot.event_bus.current_depth,
        max_depth = snapshot.event_bus.max_depth,
        events_rejected = snapshot.event_bus.events_rejected,
        warning_count = snapshot.event_bus.warning_count,
        critical_count = snapshot.event_bus.critical_count,
    );
    payload.push_str(&rate_limit_lines);
    payload
}

#[derive(Default)]
struct OutboxMetricsScrape {
    backlog_size: Option<u64>,
    payload: String,
}

fn render_registry_with_outbox_depth(handle: &MetricsHandle, backlog_size: Option<u64>) -> String {
    // The global gauge is an alias of this scrape's durable backlog, not a
    // value from the previous scrape. Hold the lock only while publishing
    // and rendering so concurrent scrapes cannot replace each other's value.
    let _scrape = OUTBOX_QUEUE_DEPTH_SCRAPE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(backlog) = backlog_size {
        update_queue_depth("outbox", i64::try_from(backlog).unwrap_or(i64::MAX));
    } else {
        // With a fixed, valid label, an absent series is already the desired state.
        drop(EVENT_BUS_QUEUE_DEPTH.remove_label_values(&["outbox"]));
    }
    handle.render()
}

async fn collect_outbox_metrics(ctx: &ServerRuntimeContext) -> OutboxMetricsScrape {
    if !EventDeliverySettingsService::active_profile(ctx).uses_outbox() {
        return OutboxMetricsScrape::default();
    }

    let backlog_size = SysEventsEntity::find()
        .filter(SysEventsColumn::Status.eq(SysEventStatus::Pending))
        .count(ctx.db())
        .await
        .ok();

    let dlq_total = SysEventsEntity::find()
        .filter(SysEventsColumn::Status.eq(SysEventStatus::Failed))
        .count(ctx.db())
        .await
        .ok();

    let retries_total = ctx
        .db()
        .query_one_raw(Statement::from_string(
            ctx.db().get_database_backend(),
            "SELECT COALESCE(SUM(retry_count), 0) AS total FROM sys_events".to_string(),
        ))
        .await
        .ok()
        .flatten()
        .and_then(|row| row.try_get::<i64>("", "total").ok());

    let pending_lag_seconds = SysEventsEntity::find()
        .filter(SysEventsColumn::Status.eq(SysEventStatus::Pending))
        .order_by_asc(SysEventsColumn::CreatedAt)
        .one(ctx.db())
        .await
        // No pending event is a healthy empty queue (lag = 0), not a
        // metrics query failure. Preserve None only for actual DB errors.
        .map(|event| pending_event_lag_seconds(event.map(|event| event.created_at), Utc::now()))
        .ok();

    if backlog_size.is_none()
        || dlq_total.is_none()
        || retries_total.is_none()
        || pending_lag_seconds.is_none()
    {
        warn!("failed to collect one or more outbox metrics");
    }

    let mut payload =
        format_outbox_metrics_optional(backlog_size, dlq_total, retries_total, pending_lag_seconds);
    let relay_metrics = ctx
        .shared_get::<Arc<EventRuntime>>()
        .and_then(|runtime| {
            runtime
                .relay_config
                .as_ref()
                .map(|relay_config| relay_config.relay.metrics())
        })
        .unwrap_or_default();
    payload.push_str(&format_outbox_relay_runtime_metrics(relay_metrics));
    OutboxMetricsScrape {
        backlog_size,
        payload,
    }
}

fn pending_event_lag_seconds(
    oldest_pending_created_at: Option<chrono::DateTime<Utc>>,
    now: chrono::DateTime<Utc>,
) -> i64 {
    oldest_pending_created_at.map_or(0, |created_at| (now - created_at).num_seconds().max(0))
}

fn format_metric_u64(value: Option<u64>) -> String {
    value.map_or_else(|| "NaN".to_string(), |value| value.to_string())
}

fn format_metric_i64(value: Option<i64>) -> String {
    value.map_or_else(|| "NaN".to_string(), |value| value.to_string())
}

fn format_outbox_metrics_optional(
    backlog_size: Option<u64>,
    dlq_total: Option<u64>,
    retries_total: Option<i64>,
    pending_lag_seconds: Option<i64>,
) -> String {
    let status = if backlog_size.is_some()
        && dlq_total.is_some()
        && retries_total.is_some()
        && pending_lag_seconds.is_some()
    {
        1
    } else {
        0
    };
    format!(
        "rustok_outbox_metrics_collection_status {status}\nrustok_outbox_backlog_size {backlog_size}\nrustok_outbox_dlq_total {dlq_total}\nrustok_outbox_retries_total {retries_total}\nrustok_outbox_pending_lag_seconds {pending_lag_seconds}\n",
        backlog_size = format_metric_u64(backlog_size),
        dlq_total = format_metric_u64(dlq_total),
        retries_total = format_metric_i64(retries_total),
        pending_lag_seconds = format_metric_i64(pending_lag_seconds),
    )
}

#[cfg(test)]
fn format_outbox_metrics(
    backlog_size: u64,
    dlq_total: u64,
    retries_total: i64,
    pending_lag_seconds: i64,
) -> String {
    format_outbox_metrics_optional(
        Some(backlog_size),
        Some(dlq_total),
        Some(retries_total),
        Some(pending_lag_seconds),
    )
}

fn format_outbox_relay_runtime_metrics(snapshot: RelayMetricsSnapshot) -> String {
    format!(
        "rustok_outbox_relay_processed_total {processed_total}\n\
rustok_outbox_relay_success_total {success_total}\n\
rustok_outbox_relay_failure_total {failure_total}\n\
rustok_outbox_relay_retry_total {retry_total}\n\
rustok_outbox_relay_dlq_total {dlq_total}\n\
rustok_outbox_relay_latency_ms_total {latency_ms_total}\n\
rustok_outbox_relay_latency_samples {processed_total}\n",
        processed_total = snapshot.processed_total,
        success_total = snapshot.success_total,
        failure_total = snapshot.failure_total,
        retry_total = snapshot.retry_total,
        dlq_total = snapshot.dlq_total,
        latency_ms_total = snapshot.latency_ms_total,
    )
}

fn render_runtime_worker_metrics(ctx: &ServerRuntimeContext) -> String {
    let stop_requested = ctx
        .shared_map::<StopHandle, _>(StopHandle::is_stopping)
        .unwrap_or(false);

    let mut payload = String::new();
    for worker in runtime_worker_snapshots(ctx) {
        payload.push_str(&format_runtime_worker_state(
            worker.name,
            worker.required,
            worker.finished,
            stop_requested,
        ));
    }
    payload.push_str(&format_runtime_worker_restart_metrics(
        outbox_relay_supervisor_metrics_snapshot(),
    ));
    payload.push_str(&format_retention_failure_metrics(
        "outbox_retention",
        outbox_retention_supervisor_metrics_snapshot().failure_total,
    ));
    payload.push_str(&format_retention_failure_metrics(
        "owner_receipt_retention",
        owner_receipt_retention_failure_total(),
    ));

    payload
}

fn format_runtime_worker_state(
    worker: &str,
    required: bool,
    handle_finished: Option<bool>,
    stop_requested: bool,
) -> String {
    let state = match (required, handle_finished) {
        (false, _) => 0,
        (true, Some(false)) => 1,
        (true, Some(true)) => 2,
        (true, None) => -1,
    };
    let lifecycle_state = RuntimeWorkerLifecycleState::from_worker_snapshot(
        required,
        handle_finished,
        stop_requested,
    );

    format!(
        "rustok_runtime_worker_state{{worker=\"{worker}\"}} {state}\n\
rustok_runtime_worker_lifecycle_state{{worker=\"{worker}\",state=\"{lifecycle_state}\"}} {lifecycle_state_value}\n",
        lifecycle_state = lifecycle_state.as_str(),
        lifecycle_state_value = lifecycle_state.metric_value(),
    )
}

fn format_runtime_worker_restart_metrics(snapshot: OutboxRelaySupervisorMetricsSnapshot) -> String {
    format!(
        "rustok_runtime_worker_restarts_total{{worker=\"outbox_relay\"}} {restart_total}\n",
        restart_total = snapshot.restart_total,
    )
}

/// Failed retention prune runs.
///
/// A failed run is retried on the next interval, so the counter distinguishes a
/// pruner that is held back by the database from one that is simply idle.
fn format_retention_failure_metrics(worker: &'static str, failure_total: u64) -> String {
    format!("rustok_runtime_worker_failures_total{{worker=\"{worker}\"}} {failure_total}\n")
}

fn render_email_backend_metrics(ctx: &ServerRuntimeContext) -> String {
    let settings = ctx.settings();
    let mut payload = format_email_backend_state(&settings.email.provider, settings.email.enabled);
    payload.push_str(&format_email_delivery_metrics(
        email_delivery_metrics_snapshot(),
    ));
    payload
}

fn format_email_backend_state(provider: &EmailProvider, smtp_enabled: bool) -> String {
    let (provider_label, state) = match provider {
        EmailProvider::None => ("none", 0),
        EmailProvider::Smtp if smtp_enabled => ("smtp", 1),
        EmailProvider::Smtp => ("smtp", 0),
    };

    format!("rustok_email_backend_state{{provider=\"{provider_label}\"}} {state}\n")
}

fn format_email_delivery_metrics(snapshot: EmailDeliveryMetricsSnapshot) -> String {
    format!(
        "rustok_email_send_success_total {success_total}\n\
rustok_email_send_failure_total {failure_total}\n\
rustok_email_send_skipped_total {skipped_total}\n",
        success_total = snapshot.success_total,
        failure_total = snapshot.failure_total,
        skipped_total = snapshot.skipped_total,
    )
}

async fn render_rbac_metrics(ctx: &ServerRuntimeContext) -> String {
    let stats = RbacService::metrics_snapshot();
    let started_at = Instant::now();
    let consistency = match load_rbac_consistency_stats(ctx).await {
        Ok(stats) => Some(stats),
        Err(_) => {
            RBAC_CONSISTENCY_QUERY_FAILURES_TOTAL.fetch_add(1, Ordering::Relaxed);
            warn!("failed to load RBAC consistency stats");
            None
        }
    };
    let latency_ms = started_at.elapsed().as_millis() as u64;
    RBAC_CONSISTENCY_QUERY_LATENCY_MS_TOTAL.fetch_add(latency_ms, Ordering::Relaxed);
    RBAC_CONSISTENCY_QUERY_LATENCY_SAMPLES.fetch_add(1, Ordering::Relaxed);

    format_rbac_metrics(
        stats,
        consistency
            .as_ref()
            .map(|value| value.users_without_roles_total),
        consistency
            .as_ref()
            .map(|value| value.orphan_user_roles_total),
        consistency
            .as_ref()
            .map(|value| value.orphan_role_permissions_total),
    )
}

async fn render_search_metrics(ctx: &ServerRuntimeContext) -> String {
    let backend = ctx.db().get_database_backend();
    let stmt = Statement::from_string(backend, search_metrics_snapshot_query(backend).to_string());

    match ctx.db().query_one_raw(stmt).await {
        Ok(Some(row)) => {
            let mut values = [
                row.try_get::<i64>("", "total_documents")
                    .ok()
                    .map(|value| value.max(0)),
                row.try_get::<i64>("", "public_documents")
                    .ok()
                    .map(|value| value.max(0)),
                row.try_get::<i64>("", "stale_documents")
                    .ok()
                    .map(|value| value.max(0)),
                row.try_get::<i64>("", "tenants_with_documents")
                    .ok()
                    .map(|value| value.max(0)),
                row.try_get::<i64>("", "lagging_tenants")
                    .ok()
                    .map(|value| value.max(0)),
                row.try_get::<i64>("", "bootstrap_pending_tenants")
                    .ok()
                    .map(|value| value.max(0)),
                row.try_get::<i64>("", "max_lag_seconds")
                    .ok()
                    .map(|value| value.max(0)),
            ];
            let timing_complete = matches!(row.try_get::<i64>("", "invalid_timestamps"), Ok(0));
            if !timing_complete {
                // Preserve counts independent of time. A partially measured
                // maximum or stale count must not look authoritative.
                for index in [2, 4, 6] {
                    values[index] = None;
                }
            }
            let complete = values.iter().all(Option::is_some);
            if !complete {
                warn!("failed to collect one or more search metrics");
            }

            format!(
                "rustok_search_metrics_collection_status {status}\nrustok_search_documents_total {total_documents}\nrustok_search_public_documents_total {public_documents}\nrustok_search_stale_documents_total {stale_documents}\nrustok_search_tenants_with_documents_total {tenants_with_documents}\nrustok_search_lagging_tenants_total {lagging_tenants}\nrustok_search_bootstrap_pending_tenants_total {bootstrap_pending_tenants}\nrustok_search_max_lag_seconds {max_lag_seconds}\n",
                status = if complete { 1 } else { 0 },
                total_documents = format_metric_i64(values[0]),
                public_documents = format_metric_i64(values[1]),
                stale_documents = format_metric_i64(values[2]),
                tenants_with_documents = format_metric_i64(values[3]),
                lagging_tenants = format_metric_i64(values[4]),
                bootstrap_pending_tenants = format_metric_i64(values[5]),
                max_lag_seconds = format_metric_i64(values[6]),
            )
        }
        Ok(None) => {
            warn!("search metrics snapshot returned no row");
            search_metrics_unavailable_payload()
        }
        Err(_) => {
            warn!("failed to load search metrics snapshot");
            search_metrics_unavailable_payload()
        }
    }
}
fn search_metrics_unavailable_payload() -> String {
    "rustok_search_metrics_collection_status 0\nrustok_search_documents_total NaN\nrustok_search_public_documents_total NaN\nrustok_search_stale_documents_total NaN\nrustok_search_tenants_with_documents_total NaN\nrustok_search_lagging_tenants_total NaN\nrustok_search_bootstrap_pending_tenants_total NaN\nrustok_search_max_lag_seconds NaN\n"
        .to_string()
}

fn search_metrics_snapshot_query(backend: DbBackend) -> &'static str {
    match backend {
        DbBackend::Sqlite => {
            // SQLite parses timestamps at millisecond precision. Integer
            // milliseconds avoid julianday floating-point errors at half seconds.
            r#"
            WITH source_tenants AS (
                SELECT tenant_id FROM nodes WHERE deleted_at IS NULL
                UNION
                SELECT tenant_id FROM products
            )
            SELECT
                CAST(COUNT(*) AS INTEGER) AS total_documents,
                COUNT(CASE
                    WHEN julianday(indexed_at) IS NULL OR julianday(updated_at) IS NULL THEN 1
                END) AS invalid_timestamps,
                CAST(COALESCE(SUM(CASE WHEN is_public THEN 1 ELSE 0 END), 0) AS INTEGER) AS public_documents,
                CAST(COALESCE(SUM(CASE WHEN julianday(indexed_at) < julianday(updated_at) THEN 1 ELSE 0 END), 0) AS INTEGER) AS stale_documents,
                CAST(COUNT(DISTINCT tenant_id) AS INTEGER) AS tenants_with_documents,
                CAST(COUNT(DISTINCT CASE WHEN julianday(indexed_at) < julianday(updated_at) THEN tenant_id END) AS INTEGER) AS lagging_tenants,
                CAST(
                    COALESCE(
                        MAX(
                            CASE
                                WHEN julianday(updated_at) > julianday(indexed_at) THEN (
                                    (CAST(strftime('%s', updated_at) AS INTEGER) - CAST(strftime('%s', indexed_at) AS INTEGER)) * 1000
                                    + CAST(substr(strftime('%f', updated_at), 4, 3) AS INTEGER)
                                    - CAST(substr(strftime('%f', indexed_at), 4, 3) AS INTEGER)
                                    + 500
                                ) / 1000
                                ELSE 0
                            END
                        ),
                        0
                    ) AS INTEGER
                ) AS max_lag_seconds,
                (
                    SELECT CAST(COUNT(*) AS INTEGER)
                    FROM source_tenants st
                    WHERE NOT EXISTS (
                        SELECT 1
                        FROM search_documents sd
                        WHERE sd.tenant_id = st.tenant_id
                    )
                ) AS bootstrap_pending_tenants
            FROM search_documents
            "#
        }
        _ => {
            r#"
            WITH source_tenants AS (
                SELECT tenant_id FROM nodes WHERE deleted_at IS NULL
                UNION
                SELECT tenant_id FROM products
            )
            SELECT
                COUNT(*)::bigint AS total_documents,
                0::bigint AS invalid_timestamps,
                COUNT(*) FILTER (WHERE is_public)::bigint AS public_documents,
                COUNT(*) FILTER (WHERE indexed_at < updated_at)::bigint AS stale_documents,
                COUNT(DISTINCT tenant_id)::bigint AS tenants_with_documents,
                COUNT(DISTINCT tenant_id) FILTER (WHERE indexed_at < updated_at)::bigint AS lagging_tenants,
                COALESCE(MAX(GREATEST(EXTRACT(EPOCH FROM (updated_at - indexed_at)), 0)), 0)::bigint AS max_lag_seconds,
                (
                    SELECT COUNT(*)::bigint
                    FROM source_tenants st
                    WHERE NOT EXISTS (
                        SELECT 1
                        FROM search_documents sd
                        WHERE sd.tenant_id = st.tenant_id
                    )
                ) AS bootstrap_pending_tenants
            FROM search_documents
            "#
        }
    }
}

fn render_auth_lifecycle_metrics() -> String {
    let stats = AuthLifecycleService::metrics_snapshot();
    format!(
        "rustok_auth_password_reset_sessions_revoked_total {password_reset_sessions_revoked_total}\n\
rustok_auth_change_password_sessions_revoked_total {change_password_sessions_revoked_total}\n\
rustok_auth_flow_inconsistency_total {flow_inconsistency_total}\n\
rustok_auth_login_inactive_user_attempt_total {login_inactive_user_attempt_total}\n\
auth_password_reset_sessions_revoked_total {password_reset_sessions_revoked_total}\n\
auth_change_password_sessions_revoked_total {change_password_sessions_revoked_total}\n\
auth_flow_inconsistency_total {flow_inconsistency_total}\n\
auth_login_inactive_user_attempt_total {login_inactive_user_attempt_total}\n",
        password_reset_sessions_revoked_total = stats.password_reset_sessions_revoked_total,
        change_password_sessions_revoked_total = stats.change_password_sessions_revoked_total,
        flow_inconsistency_total = stats.flow_inconsistency_total,
        login_inactive_user_attempt_total = stats.login_inactive_user_attempt_total,
    )
}

fn format_rbac_metrics(
    stats: RbacResolverMetricsSnapshot,
    users_without_roles_total: Option<i64>,
    orphan_user_roles_total: Option<i64>,
    orphan_role_permissions_total: Option<i64>,
) -> String {
    let consistency_metrics_available = users_without_roles_total.is_some()
        && orphan_user_roles_total.is_some()
        && orphan_role_permissions_total.is_some();
    let consistency_query_failures_total =
        RBAC_CONSISTENCY_QUERY_FAILURES_TOTAL.load(Ordering::Relaxed);
    let consistency_query_latency_ms_total =
        RBAC_CONSISTENCY_QUERY_LATENCY_MS_TOTAL.load(Ordering::Relaxed);
    let consistency_query_latency_samples =
        RBAC_CONSISTENCY_QUERY_LATENCY_SAMPLES.load(Ordering::Relaxed);
    format!(
        concat!(
            "rustok_rbac_permission_cache_hits {cache_hits}\n",
            "rustok_rbac_permission_cache_misses {cache_misses}\n",
            "rustok_rbac_permission_checks_allowed {checks_allowed}\n",
            "rustok_rbac_permission_checks_denied {checks_denied}\n",
            "rustok_rbac_permission_check_latency_ms_total {check_latency_ms_total}\n",
            "rustok_rbac_permission_check_latency_samples {check_latency_samples}\n",
            "rustok_rbac_permission_lookup_latency_ms_total {lookup_latency_ms_total}\n",
            "rustok_rbac_permission_lookup_latency_samples {lookup_latency_samples}\n",
            "rustok_rbac_permission_denied_reason_no_permissions_resolved {denied_no_permissions_resolved}\n",
            "rustok_rbac_permission_denied_reason_missing_permissions {denied_missing_permissions}\n",
            "rustok_rbac_permission_denied_reason_unknown {denied_unknown}\n",
            "rustok_rbac_claim_role_mismatch_total {claim_role_mismatch_total}\n",
            "rustok_rbac_engine_decisions_policy_total {engine_decisions_policy_total}\n",
            "rustok_rbac_engine_eval_duration_ms_total {engine_eval_duration_ms_total}\n",
            "rustok_rbac_engine_eval_duration_samples {engine_eval_duration_samples}\n",
            "rustok_rbac_users_without_roles_total {users_without_roles_total}\n",
            "rustok_rbac_orphan_user_roles_total {orphan_user_roles_total}\n",
            "rustok_rbac_orphan_role_permissions_total {orphan_role_permissions_total}\n",
            "rustok_rbac_consistency_metrics_collection_status {consistency_metrics_available}\n",
            "rustok_rbac_consistency_query_failures_total {consistency_query_failures_total}\n",
            "rustok_rbac_consistency_query_latency_ms_total {consistency_query_latency_ms_total}\n",
            "rustok_rbac_consistency_query_latency_samples {consistency_query_latency_samples}\n"
        ),
        cache_hits = stats.permission_cache_hits,
        cache_misses = stats.permission_cache_misses,
        checks_allowed = stats.permission_checks_allowed,
        checks_denied = stats.permission_checks_denied,
        check_latency_ms_total = stats.permission_check_latency_ms_total,
        check_latency_samples = stats.permission_check_latency_samples,
        lookup_latency_ms_total = stats.permission_lookup_latency_ms_total,
        lookup_latency_samples = stats.permission_lookup_latency_samples,
        denied_no_permissions_resolved = stats.denied_no_permissions_resolved,
        denied_missing_permissions = stats.denied_missing_permissions,
        denied_unknown = stats.denied_unknown,
        claim_role_mismatch_total = stats.claim_role_mismatch_total,
        engine_decisions_policy_total = stats.engine_decisions_policy_total,
        engine_eval_duration_ms_total = stats.engine_eval_duration_ms_total,
        engine_eval_duration_samples = stats.engine_eval_duration_samples,
        users_without_roles_total = format_metric_i64(users_without_roles_total),
        orphan_user_roles_total = format_metric_i64(orphan_user_roles_total),
        orphan_role_permissions_total = format_metric_i64(orphan_role_permissions_total),
        consistency_metrics_available = if consistency_metrics_available { 1 } else { 0 },
        consistency_query_failures_total = consistency_query_failures_total,
        consistency_query_latency_ms_total = consistency_query_latency_ms_total,
        consistency_query_latency_samples = consistency_query_latency_samples,
    )
}

#[cfg(test)]
mod tests {
    use super::{
        format_email_backend_state, format_email_delivery_metrics, format_outbox_metrics,
        format_outbox_relay_runtime_metrics, format_rbac_metrics, format_retention_failure_metrics,
        format_runtime_guardrail_metrics, format_runtime_worker_restart_metrics,
        format_runtime_worker_state, format_tenant_activity_metrics, format_tenant_cache_metrics,
        format_tenant_locale_cache_metrics, render_auth_lifecycle_metrics,
    };
    use crate::common::settings::EmailProvider;
    use crate::middleware::locale::TenantLocaleCacheStats;
    use crate::middleware::tenant::TenantCacheStats;
    use crate::services::auth_lifecycle::AuthLifecycleService;
    use crate::services::email::EmailDeliveryMetricsSnapshot;
    use crate::services::event_transport_factory::OutboxRelaySupervisorMetricsSnapshot;
    use crate::services::rbac_service::RbacService;
    use crate::services::runtime_guardrails::{
        EventBusGuardrailSnapshot, EventTransportGuardrailSnapshot, RateLimitGuardrailSnapshot,
        RateLimitPolicySnapshot, RemoteExecutorGuardrailSnapshot, RuntimeGuardrailRollout,
        RuntimeGuardrailSnapshot, RuntimeGuardrailStatus,
    };
    use crate::services::server_runtime_context::ServerRuntimeContext;
    use axum::{
        http::{StatusCode, header::CONTENT_TYPE},
        response::IntoResponse,
    };
    use rustok_cache::CacheService;
    use rustok_outbox::RelayMetricsSnapshot;

    #[tokio::test]
    async fn scrape_refreshes_the_search_rate_limiter_when_it_is_the_only_one_installed() {
        use crate::middleware::rate_limit::{
            RateLimitConfig, RateLimiter, SharedSearchRateLimiter,
        };
        use rustok_telemetry::metrics::RATE_LIMIT_BACKEND_STATUS;
        use std::sync::Arc;

        let ctx =
            ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), Default::default());
        let namespace = "search_rate_limit_scrape_regression";
        let limiter = RateLimiter::new_with_namespace(RateLimitConfig::default(), namespace);
        let health = RATE_LIMIT_BACKEND_STATUS.with_label_values(&[namespace, "memory"]);
        health.set(0);
        ctx.shared_insert(SharedSearchRateLimiter(Arc::new(limiter)));

        super::sync_rate_limit_metrics(&ctx).await;

        assert_eq!(health.get(), 1);
    }

    #[tokio::test]
    async fn standalone_iggy_omits_outbox_collection() {
        let mut settings = crate::common::settings::RustokSettings::default();
        settings.events.delivery_profile = crate::common::settings::EventDeliveryProfile::Iggy;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);

        let scrape = super::collect_outbox_metrics(&ctx).await;
        assert!(scrape.payload.is_empty());
        assert_eq!(scrape.backlog_size, None);
    }

    #[test]
    fn registry_outbox_alias_uses_current_backlog_and_omits_unknown_values() {
        use rustok_telemetry::{MetricsHandle, metrics::EVENT_BUS_QUEUE_DEPTH};

        let handle = MetricsHandle::new();
        handle
            .registry()
            .register(Box::new(EVENT_BUS_QUEUE_DEPTH.clone()))
            .unwrap();

        for backlog in [4, 17] {
            let payload = super::render_registry_with_outbox_depth(&handle, Some(backlog));
            let expected =
                format!("rustok_event_bus_queue_depth{{transport=\"outbox\"}} {backlog}");
            assert!(payload.lines().any(|line| line == expected), "{payload}");
        }

        let payload = super::render_registry_with_outbox_depth(&handle, None);
        assert!(!payload.contains("rustok_event_bus_queue_depth{transport=\"outbox\"}"));
    }

    fn assert_metric_line(payload: &str, metric_name: &str) {
        let has_exact_line = payload.lines().any(|line| {
            line.starts_with(metric_name) && line.as_bytes().get(metric_name.len()) == Some(&b' ')
        });
        assert!(
            has_exact_line,
            "metric line `{metric_name}` not found in payload: {payload}"
        );
    }

    fn assert_no_metric_line(payload: &str, metric_name: &str) {
        let has_exact_line = payload.lines().any(|line| {
            line.starts_with(metric_name) && line.as_bytes().get(metric_name.len()) == Some(&b' ')
        });
        assert!(
            !has_exact_line,
            "non-canonical metric line `{metric_name}` must not be published: {payload}"
        );
    }

    fn assert_metric_labeled_line(payload: &str, metric_name: &str, labels: &str) {
        let prefix = format!("{metric_name}{labels}");
        let has_exact_line = payload.lines().any(|line| {
            line.starts_with(&prefix) && line.as_bytes().get(prefix.len()) == Some(&b' ')
        });
        assert!(
            has_exact_line,
            "labeled metric line `{prefix}` not found in payload: {payload}"
        );
    }

    #[cfg(feature = "mod-product")]
    #[test]
    fn elected_product_consumer_without_handle_is_not_disabled_in_metrics() {
        use crate::common::settings::{RuntimeHostMode, RustokSettings};
        use crate::services::product_index_refresh_worker::ProductIndexRefreshWorkerHandle;
        use crate::services::server_runtime_context::ServerRuntimeContext;
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::Worker;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);
        assert!(
            super::render_runtime_worker_metrics(&ctx)
                .contains("rustok_runtime_worker_state{worker=\"product_index_refresh\"} 0\n")
        );
        ctx.require_runtime_worker::<ProductIndexRefreshWorkerHandle>();
        let payload = super::render_runtime_worker_metrics(&ctx);
        assert!(
            payload.contains("rustok_runtime_worker_state{worker=\"product_index_refresh\"} -1\n")
        );
        assert!(payload.contains("rustok_runtime_worker_lifecycle_state{worker=\"product_index_refresh\",state=\"starting\"} 1\n"));
    }

    #[tokio::test]
    async fn additional_worker_metrics_follow_host_mode_and_listener_registration() {
        use crate::common::settings::{RuntimeHostMode, RustokSettings};
        use crate::services::app_lifecycle::ModuleWorkSchedulerRequirement;
        use crate::services::module_event_dispatcher::ModuleEventDispatcherRequirement;
        use crate::services::server_runtime_context::ServerRuntimeContext;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let ctx = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        let missing = super::render_runtime_worker_metrics(&ctx);
        assert!(
            missing
                .contains("rustok_runtime_worker_state{worker=\"module_event_dispatcher\"} -1\n")
        );
        assert!(
            missing.contains("rustok_runtime_worker_state{worker=\"module_work_scheduler\"} -1\n")
        );
        ctx.shared_insert(ModuleEventDispatcherRequirement(false));
        ctx.shared_insert(ModuleWorkSchedulerRequirement(false));
        let empty = super::render_runtime_worker_metrics(&ctx);
        assert!(
            empty.contains("rustok_runtime_worker_state{worker=\"module_event_dispatcher\"} 0\n")
        );
        assert!(
            empty.contains("rustok_runtime_worker_state{worker=\"module_work_scheduler\"} 0\n")
        );
        #[cfg(feature = "mod-payment")]
        assert!(empty.contains(
            "rustok_runtime_worker_state{worker=\"payment_provider_event_recovery\"} -1\n"
        ));

        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::Api;
        settings.registry.remote_executor.enabled = true;
        let api = ServerRuntimeContext::new(db, settings);
        let disabled = super::render_runtime_worker_metrics(&api);
        assert!(
            disabled.contains("rustok_runtime_worker_state{worker=\"remote_executor_reaper\"} 0\n")
        );
        assert!(disabled.contains("rustok_runtime_worker_state{worker=\"seo_bulk\"} 0\n"));
        assert!(
            disabled.contains("rustok_runtime_worker_state{worker=\"module_work_scheduler\"} 0\n")
        );
        assert!(
            disabled
                .contains("rustok_runtime_worker_state{worker=\"module_event_dispatcher\"} 0\n")
        );
        #[cfg(feature = "mod-payment")]
        assert!(disabled.contains(
            "rustok_runtime_worker_state{worker=\"payment_provider_event_recovery\"} 0\n"
        ));
    }

    #[tokio::test]
    async fn module_work_scheduler_metrics_track_task_exit() {
        use crate::common::settings::RustokSettings;
        use crate::services::app_lifecycle::{
            ModuleWorkSchedulerHandle, ModuleWorkSchedulerRequirement,
        };
        use crate::services::server_runtime_context::ServerRuntimeContext;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());
        ctx.shared_insert(ModuleWorkSchedulerRequirement(true));
        let task = tokio::spawn(std::future::pending::<()>());
        let abort = task.abort_handle();
        ctx.shared_insert(ModuleWorkSchedulerHandle::new(task));
        assert!(
            super::render_runtime_worker_metrics(&ctx)
                .contains("rustok_runtime_worker_state{worker=\"module_work_scheduler\"} 1\n")
        );
        abort.abort();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while ctx
                .shared_map::<ModuleWorkSchedulerHandle, _>(ModuleWorkSchedulerHandle::is_finished)
                != Some(true)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(
            super::render_runtime_worker_metrics(&ctx)
                .contains("rustok_runtime_worker_state{worker=\"module_work_scheduler\"} 2\n")
        );
    }

    #[test]
    fn rbac_metrics_include_claim_role_mismatch_counter() {
        let payload =
            format_rbac_metrics(RbacService::metrics_snapshot(), Some(0), Some(0), Some(0));
        assert!(payload.contains("rustok_rbac_claim_role_mismatch_total"));
    }

    #[test]
    fn rbac_metrics_include_engine_decision_and_latency_counters() {
        let payload =
            format_rbac_metrics(RbacService::metrics_snapshot(), Some(0), Some(0), Some(0));
        assert_metric_line(&payload, "rustok_rbac_engine_decisions_policy_total");
        assert_metric_line(&payload, "rustok_rbac_engine_eval_duration_ms_total");
        assert_metric_line(&payload, "rustok_rbac_engine_eval_duration_samples");
    }

    #[test]
    fn rbac_metrics_include_users_without_roles_counter() {
        let payload =
            format_rbac_metrics(RbacService::metrics_snapshot(), Some(0), Some(0), Some(0));
        assert!(payload.contains("rustok_rbac_users_without_roles_total"));
    }

    #[test]
    fn rbac_metrics_include_orphan_user_roles_counter() {
        let payload =
            format_rbac_metrics(RbacService::metrics_snapshot(), Some(0), Some(0), Some(0));
        assert!(payload.contains("rustok_rbac_orphan_user_roles_total"));
    }

    #[test]
    fn rbac_metrics_include_orphan_role_permissions_counter() {
        let payload =
            format_rbac_metrics(RbacService::metrics_snapshot(), Some(0), Some(0), Some(0));
        assert!(payload.contains("rustok_rbac_orphan_role_permissions_total"));
    }

    #[test]
    fn rbac_metrics_include_consistency_query_failures_counter() {
        let payload =
            format_rbac_metrics(RbacService::metrics_snapshot(), Some(0), Some(0), Some(0));
        assert!(payload.contains("rustok_rbac_consistency_query_failures_total"));
    }

    #[test]
    fn rbac_metrics_include_consistency_query_latency_counters() {
        let payload =
            format_rbac_metrics(RbacService::metrics_snapshot(), Some(0), Some(0), Some(0));
        assert!(payload.contains("rustok_rbac_consistency_query_latency_ms_total"));
        assert!(payload.contains("rustok_rbac_consistency_query_latency_samples"));
    }

    #[test]
    fn rbac_metrics_render_consistency_values() {
        let payload =
            format_rbac_metrics(RbacService::metrics_snapshot(), Some(7), Some(3), Some(1));
        assert!(payload.contains("rustok_rbac_users_without_roles_total 7"));
        assert!(payload.contains("rustok_rbac_orphan_user_roles_total 3"));
        assert!(payload.contains("rustok_rbac_orphan_role_permissions_total 1"));
    }

    #[test]
    fn unavailable_rbac_consistency_metrics_are_explicit() {
        let payload = format_rbac_metrics(RbacService::metrics_snapshot(), None, None, None);
        assert!(payload.contains("rustok_rbac_consistency_metrics_collection_status 0"));
        assert!(payload.contains("rustok_rbac_users_without_roles_total NaN"));
        assert!(payload.contains("rustok_rbac_orphan_user_roles_total NaN"));
        assert!(payload.contains("rustok_rbac_orphan_role_permissions_total NaN"));
    }

    #[test]
    fn auth_lifecycle_metrics_include_required_counters() {
        AuthLifecycleService::record_flow_inconsistency();

        let payload = render_auth_lifecycle_metrics();

        assert!(payload.contains("rustok_auth_password_reset_sessions_revoked_total"));
        assert!(payload.contains("rustok_auth_change_password_sessions_revoked_total"));
        assert!(payload.contains("rustok_auth_flow_inconsistency_total"));
        assert!(payload.contains("rustok_auth_login_inactive_user_attempt_total"));
        assert!(payload.contains("auth_password_reset_sessions_revoked_total"));
        assert!(payload.contains("auth_change_password_sessions_revoked_total"));
        assert!(payload.contains("auth_flow_inconsistency_total"));
        assert!(payload.contains("auth_login_inactive_user_attempt_total"));
    }

    #[test]
    fn outbox_metrics_publish_only_canonical_names() {
        let payload = format_outbox_metrics(11, 2, 7, 42);

        assert_metric_line(&payload, "rustok_outbox_backlog_size");
        assert_metric_line(&payload, "rustok_outbox_dlq_total");
        assert_metric_line(&payload, "rustok_outbox_retries_total");
        assert_metric_line(&payload, "rustok_outbox_pending_lag_seconds");
        assert_no_metric_line(&payload, "outbox_backlog_size");
        assert_no_metric_line(&payload, "outbox_dlq_total");
        assert_no_metric_line(&payload, "outbox_retries_total");
        assert!(payload.contains("rustok_outbox_backlog_size 11"));
        assert!(payload.contains("rustok_outbox_dlq_total 2"));
        assert!(payload.contains("rustok_outbox_retries_total 7"));
        assert!(payload.contains("rustok_outbox_pending_lag_seconds 42"));
    }

    #[test]
    fn outbox_relay_runtime_metrics_include_throughput_and_latency_counters() {
        let payload = format_outbox_relay_runtime_metrics(RelayMetricsSnapshot {
            success_total: 8,
            failure_total: 2,
            retry_total: 3,
            dlq_total: 1,
            latency_ms_total: 250,
            processed_total: 10,
        });

        assert_metric_line(&payload, "rustok_outbox_relay_processed_total");
        assert_metric_line(&payload, "rustok_outbox_relay_success_total");
        assert_metric_line(&payload, "rustok_outbox_relay_failure_total");
        assert_metric_line(&payload, "rustok_outbox_relay_retry_total");
        assert_metric_line(&payload, "rustok_outbox_relay_dlq_total");
        assert_metric_line(&payload, "rustok_outbox_relay_latency_ms_total");
        assert_metric_line(&payload, "rustok_outbox_relay_latency_samples");
        assert!(payload.contains("rustok_outbox_relay_processed_total 10"));
        assert!(payload.contains("rustok_outbox_relay_latency_ms_total 250"));
    }

    #[test]
    fn runtime_worker_metrics_encode_disabled_running_stopped_and_missing_states() {
        let disabled = format_runtime_worker_state("remote_executor_reaper", false, None, false);
        assert!(
            disabled.contains("rustok_runtime_worker_state{worker=\"remote_executor_reaper\"} 0\n")
        );
        assert!(disabled.contains(
            "rustok_runtime_worker_lifecycle_state{worker=\"remote_executor_reaper\",state=\"ready\"} 2\n"
        ));

        let running = format_runtime_worker_state("outbox_relay", true, Some(false), false);
        assert!(running.contains("rustok_runtime_worker_state{worker=\"outbox_relay\"} 1\n"));
        assert!(running.contains(
            "rustok_runtime_worker_lifecycle_state{worker=\"outbox_relay\",state=\"ready\"} 2\n"
        ));

        let stopped = format_runtime_worker_state("outbox_relay", true, Some(true), false);
        assert!(stopped.contains("rustok_runtime_worker_state{worker=\"outbox_relay\"} 2\n"));
        assert!(stopped.contains(
            "rustok_runtime_worker_lifecycle_state{worker=\"outbox_relay\",state=\"failed\"} 5\n"
        ));

        let missing = format_runtime_worker_state("outbox_relay", true, None, false);
        assert!(missing.contains("rustok_runtime_worker_state{worker=\"outbox_relay\"} -1\n"));
        assert!(missing.contains(
            "rustok_runtime_worker_lifecycle_state{worker=\"outbox_relay\",state=\"starting\"} 1\n"
        ));

        let stopping = format_runtime_worker_state("outbox_relay", true, Some(false), true);
        assert!(stopping.contains(
            "rustok_runtime_worker_lifecycle_state{worker=\"outbox_relay\",state=\"stopping\"} 4\n"
        ));
    }

    #[test]
    fn runtime_worker_failure_metrics_include_retention_counters() {
        for worker in ["outbox_retention", "owner_receipt_retention"] {
            let payload = format_retention_failure_metrics(worker, 3);
            assert_eq!(
                payload,
                format!("rustok_runtime_worker_failures_total{{worker=\"{worker}\"}} 3\n")
            );
        }
    }

    #[test]
    fn runtime_worker_restart_metrics_include_outbox_relay_counter() {
        let payload = format_runtime_worker_restart_metrics(OutboxRelaySupervisorMetricsSnapshot {
            restart_total: 4,
        });

        assert_metric_labeled_line(
            &payload,
            "rustok_runtime_worker_restarts_total",
            "{worker=\"outbox_relay\"}",
        );
        assert!(
            payload.contains("rustok_runtime_worker_restarts_total{worker=\"outbox_relay\"} 4")
        );
    }

    #[test]
    fn email_backend_metrics_encode_disabled_and_enabled_states() {
        assert_eq!(
            format_email_backend_state(&EmailProvider::None, false),
            "rustok_email_backend_state{provider=\"none\"} 0\n"
        );
        assert_eq!(
            format_email_backend_state(&EmailProvider::Smtp, true),
            "rustok_email_backend_state{provider=\"smtp\"} 1\n"
        );
    }

    #[test]
    fn email_delivery_metrics_include_success_failure_and_skipped_counters() {
        let payload = format_email_delivery_metrics(EmailDeliveryMetricsSnapshot {
            success_total: 3,
            failure_total: 2,
            skipped_total: 1,
        });

        assert_metric_line(&payload, "rustok_email_send_success_total");
        assert_metric_line(&payload, "rustok_email_send_failure_total");
        assert_metric_line(&payload, "rustok_email_send_skipped_total");
        assert!(payload.contains("rustok_email_send_success_total 3"));
        assert!(payload.contains("rustok_email_send_failure_total 2"));
        assert!(payload.contains("rustok_email_send_skipped_total 1"));
    }

    #[tokio::test]
    async fn cache_service_metrics_include_runtime_lifecycle_gauges() {
        let cache = CacheService::from_url(None);
        let payload = cache.prometheus_metrics().await;

        assert_metric_line(&payload, "rustok_cache_redis_configured");
        assert_metric_line(&payload, "rustok_cache_redis_healthy");
        assert_metric_line(&payload, "rustok_cache_metrics_enabled");
        assert_metric_line(&payload, "rustok_cache_in_flight_loads");
    }

    #[test]
    fn tenant_cache_metrics_include_coalesced_requests_counter() {
        let payload = format_tenant_cache_metrics(TenantCacheStats {
            hits: 21,
            misses: 5,
            evictions: 1,
            negative_hits: 3,
            negative_misses: 8,
            negative_evictions: 0,
            entries: 7,
            negative_entries: 2,
            negative_inserts: 4,
            coalesced_requests: 13,
            invalidation_listener_status: 2,
        });

        assert_metric_line(&payload, "rustok_tenant_cache_coalesced_requests");
        assert!(payload.contains("rustok_tenant_cache_coalesced_requests 13"));
    }

    #[test]
    fn tenant_locale_cache_metrics_include_hot_path_counters() {
        let payload = format_tenant_locale_cache_metrics(TenantLocaleCacheStats {
            hits: 8,
            misses: 2,
            db_queries: 2,
            invalidations: 1,
            entries: 3,
        });

        assert_metric_line(&payload, "rustok_tenant_locale_cache_hits_total");
        assert_metric_line(&payload, "rustok_tenant_locale_cache_misses_total");
        assert_metric_line(&payload, "rustok_tenant_locale_db_queries_total");
        assert_metric_line(&payload, "rustok_tenant_locale_cache_invalidations_total");
        assert_metric_line(&payload, "rustok_tenant_locale_cache_entries");
        assert!(payload.contains("rustok_tenant_locale_cache_hits_total 8"));
        assert!(payload.contains("rustok_tenant_locale_cache_misses_total 2"));
        assert!(payload.contains("rustok_tenant_locale_db_queries_total 2"));
    }

    #[test]
    fn metric_formatters_render_unknown_values_as_nan() {
        assert_eq!(super::format_metric_u64(None), "NaN");
        assert_eq!(super::format_metric_i64(None), "NaN");
    }

    #[test]
    fn empty_outbox_is_healthy_and_has_zero_pending_lag() {
        let now = chrono::Utc::now();
        assert_eq!(super::pending_event_lag_seconds(None, now), 0);
        assert_eq!(
            super::pending_event_lag_seconds(Some(now - chrono::Duration::seconds(12)), now),
            12
        );
        assert_eq!(
            super::pending_event_lag_seconds(Some(now + chrono::Duration::seconds(30)), now),
            0
        );
        let payload = super::format_outbox_metrics_optional(Some(0), Some(0), Some(0), Some(0));
        assert!(payload.contains("rustok_outbox_metrics_collection_status 1"));
        assert!(payload.contains("rustok_outbox_pending_lag_seconds 0"));
    }

    #[test]
    fn unavailable_outbox_metrics_are_explicit() {
        let payload = super::format_outbox_metrics_optional(Some(3), None, Some(2), None);
        assert!(payload.contains("rustok_outbox_metrics_collection_status 0"));
        assert!(payload.contains("rustok_outbox_backlog_size 3"));
        assert!(payload.contains("rustok_outbox_dlq_total NaN"));
        assert!(payload.contains("rustok_outbox_pending_lag_seconds NaN"));
    }

    async fn sqlite_search_metrics_fixture() -> ServerRuntimeContext {
        use sea_orm::ConnectionTrait;

        let db = sea_orm::Database::connect("sqlite::memory:")
            .await
            .expect("sqlite test database");
        for statement in [
            "CREATE TABLE nodes (tenant_id TEXT, deleted_at TEXT)",
            "CREATE TABLE products (tenant_id TEXT)",
            "CREATE TABLE search_documents (tenant_id TEXT, is_public BOOLEAN, indexed_at TEXT, updated_at TEXT)",
        ] {
            db.execute_unprepared(statement).await.expect("test schema");
        }
        ServerRuntimeContext::new(db, crate::common::settings::RustokSettings::default())
    }

    #[tokio::test]
    async fn sqlite_empty_search_index_reports_zero_counts() {
        let ctx = sqlite_search_metrics_fixture().await;
        let payload = super::render_search_metrics(&ctx).await;
        for metric in [
            "rustok_search_documents_total",
            "rustok_search_public_documents_total",
            "rustok_search_stale_documents_total",
            "rustok_search_tenants_with_documents_total",
            "rustok_search_lagging_tenants_total",
            "rustok_search_bootstrap_pending_tenants_total",
            "rustok_search_max_lag_seconds",
        ] {
            assert!(payload.contains(&format!("{metric} 0\n")), "{payload}");
        }
        assert!(payload.contains("rustok_search_metrics_collection_status 1\n"));
        assert!(!payload.contains("NaN"));
    }

    #[tokio::test]
    async fn sqlite_empty_index_with_source_reports_bootstrap_pending() {
        use sea_orm::ConnectionTrait;

        let ctx = sqlite_search_metrics_fixture().await;
        ctx.db()
            .execute_unprepared(
                "INSERT INTO nodes (tenant_id, deleted_at) VALUES ('bootstrap', NULL)",
            )
            .await
            .unwrap();
        let payload = super::render_search_metrics(&ctx).await;
        assert!(payload.contains("rustok_search_metrics_collection_status 1\n"));
        assert!(payload.contains("rustok_search_documents_total 0\n"));
        assert!(payload.contains("rustok_search_bootstrap_pending_tenants_total 1\n"));
        assert!(!payload.contains("NaN"));
    }

    #[tokio::test]
    async fn sqlite_search_metrics_distinguish_indexed_and_bootstrap_tenants() {
        use sea_orm::ConnectionTrait;

        let ctx = sqlite_search_metrics_fixture().await;
        ctx.db().execute_unprepared(
            "INSERT INTO nodes (tenant_id, deleted_at) VALUES ('indexed', NULL), ('bootstrap', NULL)",
        ).await.unwrap();
        ctx.db().execute_unprepared(
            "INSERT INTO search_documents (tenant_id, is_public, indexed_at, updated_at) VALUES \
             ('indexed', 1, '2024-01-01 00:00:00', '2024-01-01 00:00:10'), \
             ('indexed', 0, '2024-01-01 00:00:10', '2024-01-01 00:00:10')",
        ).await.unwrap();
        let payload = super::render_search_metrics(&ctx).await;
        for expected in [
            "rustok_search_metrics_collection_status 1\n",
            "rustok_search_documents_total 2\n",
            "rustok_search_public_documents_total 1\n",
            "rustok_search_stale_documents_total 1\n",
            "rustok_search_tenants_with_documents_total 1\n",
            "rustok_search_lagging_tenants_total 1\n",
            "rustok_search_bootstrap_pending_tenants_total 1\n",
            "rustok_search_max_lag_seconds 10\n",
        ] {
            assert!(payload.contains(expected), "{payload}");
        }
        assert!(!payload.contains("NaN"));
    }

    #[tokio::test]
    async fn sqlite_search_metrics_with_invalid_timestamps_mark_only_timing_unknown() {
        use sea_orm::ConnectionTrait;

        let ctx = sqlite_search_metrics_fixture().await;
        ctx.db()
            .execute_unprepared(
                "INSERT INTO search_documents VALUES
                 ('tenant', 1, '2024-01-01 00:00:00', '2024-01-01 00:00:10'),
                 ('tenant', 0, 'invalid', '2024-01-01 00:00:10')",
            )
            .await
            .unwrap();
        let payload = super::render_search_metrics(&ctx).await;
        for sample in [
            "rustok_search_metrics_collection_status 0\n",
            "rustok_search_documents_total 2\n",
            "rustok_search_public_documents_total 1\n",
            "rustok_search_stale_documents_total NaN\n",
            "rustok_search_lagging_tenants_total NaN\n",
            "rustok_search_max_lag_seconds NaN\n",
        ] {
            assert!(payload.contains(sample), "{payload}");
        }
    }

    #[tokio::test]
    async fn sqlite_search_metrics_round_half_second_boundaries() {
        use sea_orm::ConnectionTrait;

        let ctx = sqlite_search_metrics_fixture().await;
        for (indexed, updated, expected, stale) in [
            ("2024-01-01 00:00:04.000", "2024-01-01 00:00:04.499", 0, 1),
            ("2024-01-01 00:00:04.000", "2024-01-01 00:00:04.500", 1, 1),
            ("2024-01-01 00:00:04.000", "2024-01-01 00:00:05.499", 1, 1),
            ("2024-01-01 00:00:04.000", "2024-01-01 00:00:05.500", 2, 1),
            ("2024-01-01 00:00:59.900", "2024-01-01 00:01:00.400", 1, 1),
            ("1969-12-31 23:59:59.750", "1970-01-01 00:00:00.250", 1, 1),
            (
                "2024-01-01 01:00:00.000+01:00",
                "2024-01-01 00:00:01.000+00:00",
                1,
                1,
            ),
            (
                "2024-01-01 00:00:01.000+00:00",
                "2024-01-01 01:00:00.000+01:00",
                0,
                0,
            ),
        ] {
            ctx.db()
                .execute_unprepared("DELETE FROM search_documents")
                .await
                .unwrap();
            ctx.db()
                .execute_unprepared(&format!(
                    "INSERT INTO search_documents VALUES ('tenant', 1, '{indexed}', '{updated}')"
                ))
                .await
                .unwrap();
            let payload = super::render_search_metrics(&ctx).await;
            assert!(payload.contains("rustok_search_metrics_collection_status 1\n"));
            assert!(
                payload.contains(&format!("rustok_search_stale_documents_total {stale}\n")),
                "{indexed} -> {updated}: {payload}"
            );
            assert!(
                payload.contains(&format!("rustok_search_lagging_tenants_total {stale}\n")),
                "{indexed} -> {updated}: {payload}"
            );
            assert!(
                payload.contains(&format!("rustok_search_max_lag_seconds {expected}\n")),
                "{indexed} -> {updated}: {payload}"
            );
        }
    }

    #[tokio::test]
    async fn sqlite_search_metrics_missing_tables_remain_unavailable() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let ctx = ServerRuntimeContext::new(db, crate::common::settings::RustokSettings::default());
        let payload = super::render_search_metrics(&ctx).await;
        assert!(payload.contains("rustok_search_metrics_collection_status 0\n"));
        assert!(payload.contains("rustok_search_documents_total NaN\n"));
    }

    #[test]
    fn unavailable_search_metrics_are_explicit() {
        let payload = super::search_metrics_unavailable_payload();
        assert!(payload.contains("rustok_search_metrics_collection_status 0"));
        assert!(payload.contains("rustok_search_documents_total NaN"));
        assert!(payload.contains("rustok_search_max_lag_seconds NaN"));
    }

    #[tokio::test]
    async fn tenant_activity_metrics_count_one_snapshot_and_report_unavailable_data() {
        use sea_orm::{ConnectionTrait, Database};

        let db = Database::connect("sqlite::memory:").await.unwrap();
        let ctx = ServerRuntimeContext::new(db, Default::default());
        let unavailable = super::render_tenant_activity_metrics(&ctx).await;
        assert!(unavailable.contains("rustok_tenant_activity_metrics_collection_status 0\n"));
        assert!(unavailable.contains("rustok_tenant_total NaN\n"));

        ctx.db()
            .execute_unprepared("CREATE TABLE tenants (is_active BOOLEAN NOT NULL)")
            .await
            .unwrap();
        let empty = super::render_tenant_activity_metrics(&ctx).await;
        assert!(empty.contains("rustok_tenant_activity_metrics_collection_status 1\n"));
        assert!(empty.contains("rustok_tenant_total 0\n"));

        ctx.db()
            .execute_unprepared("INSERT INTO tenants (is_active) VALUES (TRUE), (TRUE), (FALSE)")
            .await
            .unwrap();
        let observed = super::render_tenant_activity_metrics(&ctx).await;
        assert!(observed.contains("rustok_tenant_active_total 2\n"));
        assert!(observed.contains("rustok_tenant_inactive_total 1\n"));
        assert!(observed.contains("rustok_tenant_total 3\n"));
    }

    #[test]
    fn tenant_activity_metrics_include_active_inactive_and_total() {
        let payload = format_tenant_activity_metrics(9, 4);

        assert_metric_line(&payload, "rustok_tenant_active_total");
        assert_metric_line(&payload, "rustok_tenant_inactive_total");
        assert_metric_line(&payload, "rustok_tenant_total");
        assert!(payload.contains("rustok_tenant_total 13"));
    }

    #[test]
    fn runtime_guardrail_metrics_include_rate_limit_policy_config() {
        let payload = format_runtime_guardrail_metrics(&RuntimeGuardrailSnapshot {
            status: RuntimeGuardrailStatus::Ok,
            observed_status: RuntimeGuardrailStatus::Ok,
            rollout: RuntimeGuardrailRollout::Observe,
            host_mode: "full".to_string(),
            runtime_dependencies_enabled: true,
            reasons: Vec::new(),
            rate_limits: vec![RateLimitGuardrailSnapshot {
                namespace: "oauth",
                backend: "redis",
                distributed: true,
                policy: RateLimitPolicySnapshot {
                    enabled: true,
                    max_requests: 35,
                    window_seconds: 60,
                    trusted_auth_dimensions: true,
                    memory_warning_entries: 1_000,
                    memory_critical_entries: 5_000,
                },
                active_clients: 7,
                total_entries: 11,
                healthy: true,
                state: RuntimeGuardrailStatus::Ok,
            }],
            event_bus: EventBusGuardrailSnapshot {
                backpressure_enabled: false,
                current_depth: 0,
                max_depth: 0,
                state: RuntimeGuardrailStatus::Ok,
                events_rejected: 0,
                warning_count: 0,
                critical_count: 0,
            },
            event_transport: EventTransportGuardrailSnapshot {
                relay_fallback_active: false,
                channel_capacity: 128,
            },
            remote_executor: RemoteExecutorGuardrailSnapshot {
                enabled: true,
                token_configured: true,
                lease_ttl_ms: 120_000,
                requeue_scan_interval_ms: 15_000,
                active_claims: 2,
                expired_claims: 1,
                state: RuntimeGuardrailStatus::Degraded,
            },
        });

        assert_metric_labeled_line(
            &payload,
            "rustok_runtime_guardrail_rate_limit_config",
            "{namespace=\"oauth\",setting=\"enabled\"}",
        );
        assert_metric_labeled_line(
            &payload,
            "rustok_runtime_guardrail_rate_limit_config",
            "{namespace=\"oauth\",setting=\"max_requests\"}",
        );
        assert_metric_labeled_line(
            &payload,
            "rustok_runtime_guardrail_rate_limit_config",
            "{namespace=\"oauth\",setting=\"trusted_auth_dimensions\"}",
        );
        assert_metric_labeled_line(
            &payload,
            "rustok_runtime_guardrail_rate_limit_config",
            "{namespace=\"oauth\",setting=\"memory_critical_entries\"}",
        );
        assert!(payload.contains("rustok_runtime_guardrail_runtime_dependencies_enabled 1"));
        assert!(payload.contains("rustok_runtime_guardrail_host_mode{mode=\"full\"} 1"));
        assert!(payload.contains("rustok_runtime_guardrail_remote_executor_enabled 1"));
        assert!(payload.contains("rustok_runtime_guardrail_remote_executor_expired_claims 1"));
    }

    #[test]
    fn disabled_metrics_response_has_status_and_content_type() {
        let response = (
            StatusCode::SERVICE_UNAVAILABLE,
            [(CONTENT_TYPE, "text/plain; charset=utf-8")],
            "metrics disabled",
        )
            .into_response();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            response.headers().get(CONTENT_TYPE).unwrap(),
            "text/plain; charset=utf-8"
        );
    }
}
