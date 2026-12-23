//! Health check endpoints for K8s probes and module health aggregation

use crate::error::Result;
use axum::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
#[cfg(test)]
use chrono::Utc;
use futures_util::{FutureExt, StreamExt, future::BoxFuture, stream};
use rustok_api::{HostAuthority, HostAuthorityContext};
use rustok_core::{HealthStatus, ModuleRegistry, RusToKModule};
use rustok_events_module::readiness::{
    self as events_readiness, DeliveryLagProbe, EventModuleReadiness, EventSchemaScope,
    EventStorageReadiness,
};
use rustok_web::json_response;
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use utoipa::ToSchema;

use crate::common::settings::{EmailProvider, EventDeliveryProfile, RustokSettings};
use crate::middleware::rate_limit::RateLimitNamespace;
use crate::middleware::tenant::{
    TenantInvalidationListenerStatus, tenant_invalidation_listener_snapshot,
};
use crate::services::app_lifecycle::{
    RuntimeWorkerLifecycleState, StopHandle, event_forwarder_snapshot, runtime_worker_snapshots,
    serving_runtime_worker_snapshots,
};
use crate::services::event_delivery_settings_service::EventDeliverySettingsService;
use crate::services::runtime_guardrails::{
    RuntimeGuardrailSnapshot, RuntimeGuardrailStatus, collect_runtime_guardrail_snapshot,
};
use crate::services::server_runtime_context::ServerRuntimeContext;

const HEALTH_CHECK_TIMEOUT: Duration = Duration::from_secs(2);
// A probe has one bounded budget even when several dependencies are slow.
const READINESS_TIMEOUT: Duration = Duration::from_secs(5);
const READINESS_CONCURRENCY: usize = 32;
const CIRCUIT_BREAKER_FAILURE_THRESHOLD: u32 = 3;
const CIRCUIT_BREAKER_COOLDOWN: Duration = Duration::from_secs(30);
const CRITICAL_MODULES: &[&str] = &["content", "commerce"];

/// Failure history belongs to one host runtime. A process-global name-keyed
/// circuit could make a healthy host inherit another runtime's outage.
#[derive(Clone, Default)]
struct ReadinessCircuitRegistry(Arc<Mutex<HashMap<String, Arc<ReadinessCircuit>>>>);

impl ReadinessCircuitRegistry {
    fn circuit(&self, name: &str) -> Arc<ReadinessCircuit> {
        let mut circuits = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        circuits.entry(name.to_string()).or_default().clone()
    }
}

#[derive(Default)]
struct ReadinessCircuit {
    state: tokio::sync::Mutex<CircuitState>,
    completed_observations: AtomicU64,
}

impl ReadinessCircuit {
    fn observation_sequence(&self) -> u64 {
        self.completed_observations.load(Ordering::Acquire)
    }

    fn record_observation(
        &self,
        state: &mut CircuitState,
        name: &str,
        result: std::result::Result<(), String>,
    ) {
        state.record_observation(name, result);
        self.completed_observations.fetch_add(1, Ordering::Release);
    }
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum ReadinessStatus {
    Ok,
    Degraded,
    Unhealthy,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum DependencyCriticality {
    Critical,
    NonCritical,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct HealthResponse {
    pub status: &'static str,
    pub app: &'static str,
    pub version: &'static str,
}

#[derive(Debug, Clone, Serialize)]
struct ReadinessCheck {
    name: String,
    kind: &'static str,
    criticality: DependencyCriticality,
    status: ReadinessStatus,
    latency_ms: u128,
    reason: Option<String>,
}

struct PendingReadinessCheck {
    timeout: ReadinessCheck,
    future: BoxFuture<'static, ReadinessCheck>,
}

impl PendingReadinessCheck {
    fn new(
        name: impl Into<String>,
        kind: &'static str,
        criticality: DependencyCriticality,
        future: impl std::future::Future<Output = ReadinessCheck> + Send + 'static,
    ) -> Self {
        Self {
            timeout: ReadinessCheck {
                name: name.into(),
                kind,
                criticality,
                status: status_for_failure(criticality),
                latency_ms: READINESS_TIMEOUT.as_millis(),
                reason: Some("overall readiness deadline exceeded".to_string()),
            },
            future: future.boxed(),
        }
    }

    fn guarded<F, Fut>(
        circuits: &ReadinessCircuitRegistry,
        name: impl Into<String>,
        kind: &'static str,
        criticality: DependencyCriticality,
        check: F,
    ) -> Self
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: std::future::Future<Output = std::result::Result<(), String>> + Send + 'static,
    {
        Self::guarded_with_own_budget(circuits, name, kind, criticality, move || async move {
            match tokio::time::timeout(HEALTH_CHECK_TIMEOUT, check()).await {
                Ok(result) => result,
                Err(_) => Err("health check timed out".to_string()),
            }
        })
    }

    /// Keep circuit accounting, but let a multi-stage check enforce its own
    /// I/O timeouts. The overall readiness deadline still applies.
    fn guarded_with_own_budget<F, Fut>(
        circuits: &ReadinessCircuitRegistry,
        name: impl Into<String>,
        kind: &'static str,
        criticality: DependencyCriticality,
        check: F,
    ) -> Self
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: std::future::Future<Output = std::result::Result<(), String>> + Send + 'static,
    {
        let circuits = circuits.clone();
        let name = name.into();
        Self::new(name.clone(), kind, criticality, async move {
            run_guarded_check(&circuits, &name, criticality, kind, check).await
        })
    }
}

#[derive(Debug, Clone, Serialize)]
struct ReadinessResponse {
    status: ReadinessStatus,
    checks: Vec<ReadinessCheck>,
    modules: Vec<ReadinessCheck>,
    degraded_reasons: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ReadinessProfile {
    registry_only: bool,
    runs_background_workers: bool,
}

impl ReadinessProfile {
    fn from_settings(settings: &RustokSettings) -> Self {
        Self {
            registry_only: settings.runtime.is_registry_only(),
            runs_background_workers: settings.runtime.runs_background_workers(),
        }
    }

    fn includes_runtime_dependencies(self) -> bool {
        !self.registry_only
    }

    fn includes_module_health(self) -> bool {
        !self.registry_only
    }

    fn includes_local_worker_checks(self) -> bool {
        self.runs_background_workers
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ModuleHealth {
    pub slug: String,
    pub name: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ModulesHealthResponse {
    pub status: &'static str,
    pub modules: Vec<ModuleHealth>,
}

#[derive(Debug, Default)]
struct CircuitState {
    consecutive_failures: u32,
    open_until: Option<Instant>,
    last_observation: Option<std::result::Result<(), String>>,
}

impl CircuitState {
    fn open_for(&self, now: Instant) -> Option<Duration> {
        self.open_until
            .and_then(|until| until.checked_duration_since(now))
            .filter(|remaining| !remaining.is_zero())
    }

    fn record_observation(&mut self, name: &str, result: std::result::Result<(), String>) {
        if result.is_ok() {
            self.consecutive_failures = 0;
            self.open_until = None;
        } else {
            // An expired open circuit is half-open. Its next real failure
            // immediately reopens it, rather than resetting the failure streak.
            self.consecutive_failures = self.consecutive_failures.saturating_add(1);
            if self.consecutive_failures >= CIRCUIT_BREAKER_FAILURE_THRESHOLD {
                self.open_until = Some(Instant::now() + CIRCUIT_BREAKER_COOLDOWN);
                tracing::warn!(
                    name,
                    threshold = CIRCUIT_BREAKER_FAILURE_THRESHOLD,
                    "Health check circuit breaker tripped open"
                );
            }
        }
        self.last_observation = Some(result);
    }
}

/// GET /health - Basic health check
#[utoipa::path(
    get,
    path = "/health",
    tag = "health",
    responses(
        (status = 200, description = "Service is healthy", body = HealthResponse)
    )
)]
pub async fn health() -> Result<Response> {
    tracing::debug!("health::health entry");
    Ok(json_response(HealthResponse {
        status: "ok",
        app: "rustok",
        version: env!("CARGO_PKG_VERSION"),
    }))
}

/// GET /health/live - K8s liveness probe
/// Always returns 200 if the process is running
#[utoipa::path(
    get,
    path = "/health/live",
    tag = "health",
    responses(
        (status = 200, description = "Process is alive")
    )
)]
pub async fn live() -> Result<Response> {
    tracing::debug!("health::live entry");
    Ok(json_response(serde_json::json!({ "status": "ok" })))
}

/// GET /health/ready - K8s readiness probe
/// Anonymous callers receive only the aggregate status; host operators with read
/// authority receive the full dependency and module diagnostics.
#[utoipa::path(
    get,
    path = "/health/ready",
    tag = "health",
    responses(
        (status = 200, description = "Aggregate readiness status; detailed checks require host read authority"),
        (status = 503, description = "Unhealthy aggregate status; detailed checks require host read authority")
    )
)]
pub async fn ready(
    State(ctx): State<ServerRuntimeContext>,
    Extension(registry): Extension<ModuleRegistry>,
) -> Result<Response> {
    let include_details = readiness_details_authorized();
    let response =
        redact_readiness_details(collect_readiness(ctx, registry).await, include_details);
    Ok((readiness_http_status(response.status), axum::Json(response)).into_response())
}

async fn collect_readiness(
    ctx: ServerRuntimeContext,
    registry: ModuleRegistry,
) -> ReadinessResponse {
    let deadline = tokio::time::Instant::now() + READINESS_TIMEOUT;
    let settings = ctx.settings();
    let profile = ReadinessProfile::from_settings(settings);
    let circuits = ctx.shared_get_or_insert_with(ReadinessCircuitRegistry::default);
    let mut pending = Vec::new();
    {
        let db = ctx.db_clone();
        pending.push(PendingReadinessCheck::guarded(
            &circuits,
            "database",
            "dependency",
            DependencyCriticality::Critical,
            move || async move { check_database(&db).await },
        ));
    }
    {
        let ctx = ctx.clone();
        pending.push(PendingReadinessCheck::guarded(
            &circuits,
            "database_schema",
            "dependency",
            DependencyCriticality::Critical,
            move || async move { check_required_database_schema(&ctx, ctx.settings()).await },
        ));
    }
    if !settings.runtime.is_worker_only() {
        let ctx = ctx.clone();
        let registry_only = settings.runtime.is_registry_only();
        pending.push(PendingReadinessCheck::guarded(
            &circuits,
            "registry_catalog_schema",
            "dependency",
            if registry_only {
                DependencyCriticality::Critical
            } else {
                DependencyCriticality::NonCritical
            },
            move || async move { check_registry_catalog_schema(ctx.db(), registry_only).await },
        ));
    }
    {
        let ctx = ctx.clone();
        pending.push(PendingReadinessCheck::guarded(
            &circuits,
            "cache_backend",
            "dependency",
            DependencyCriticality::NonCritical,
            move || async move { check_cache_backend(&ctx).await },
        ));
    }
    let mut checks = vec![marketplace_provider_check(&ctx)];
    let mut module_checks = Vec::new();
    let mut host_backed_modules = Vec::new();

    if profile.includes_runtime_dependencies() {
        {
            let ctx = ctx.clone();
            pending.push(PendingReadinessCheck::guarded(
                &circuits,
                "tenant_cache_invalidation",
                "dependency",
                DependencyCriticality::NonCritical,
                move || async move { check_tenant_invalidation_listener(&ctx).await },
            ));
        }
        {
            let ctx = ctx.clone();
            pending.push(PendingReadinessCheck::guarded(
                &circuits,
                "event_transport",
                "dependency",
                DependencyCriticality::Critical,
                move || async move { check_event_transport(&ctx).await },
            ));
        }
        if settings.rate_limit.enabled {
            for namespace in RateLimitNamespace::ALL {
                let ctx = ctx.clone();
                pending.push(PendingReadinessCheck::guarded(
                    &circuits,
                    format!("rate_limit:{}", namespace.as_str()),
                    "dependency",
                    DependencyCriticality::Critical,
                    move || async move { check_rate_limit_backend(&ctx, namespace).await },
                ));
            }
        }
        pending.extend(pending_search_backend_check(&circuits, &settings.search));
        {
            let ctx = ctx.clone();
            // This aggregate can contain critical guardrails. Without its
            // result, there is no evidence that the host passed them.
            pending.push(PendingReadinessCheck::new(
                "runtime_guardrails",
                "guardrail",
                DependencyCriticality::Critical,
                async move { check_runtime_guardrails(&ctx).await },
            ));
        }
        if let Some(probe) = ctx
            .shared_get::<Arc<crate::services::event_transport_factory::EventRuntime>>()
            .and_then(|runtime| {
                runtime
                    .delivery_lag_probe(ctx.db(), settings.readiness.outbox_max_pending_lag_seconds)
            })
        {
            pending.push(PendingReadinessCheck::new(
                probe.name(),
                "lag",
                DependencyCriticality::NonCritical,
                async move { check_delivery_lag(&probe).await },
            ));
        }
        if settings.features.search_indexing {
            let ctx = ctx.clone();
            pending.push(PendingReadinessCheck::new(
                "search_index_lag",
                "lag",
                DependencyCriticality::NonCritical,
                async move { check_search_index_lag(&ctx, ctx.settings()).await },
            ));
        }
        if let Some(disabled) = email_backend_disabled_check(settings) {
            checks.push(disabled);
        } else {
            let ctx = ctx.clone();
            pending.push(PendingReadinessCheck::guarded(
                &circuits,
                "email_backend",
                "dependency",
                DependencyCriticality::NonCritical,
                move || async move { crate::services::email::check_email_backend(&ctx).await },
            ));
        }
        pending.push(pending_storage_check(&circuits, ctx.clone()));
    } else {
        checks.push(ReadinessCheck {
            name: "host_mode".to_string(),
            kind: "runtime",
            criticality: DependencyCriticality::NonCritical,
            status: ReadinessStatus::Ok,
            latency_ms: 0,
            reason: Some("registry_only host mode skips runtime-only readiness checks".to_string()),
        });
    }

    if profile.includes_module_health() {
        for module in registry.modules() {
            // These built-in hooks intentionally cannot inspect their live
            // host dependencies. Project their real checks after those run.
            if matches!(module.slug(), "email" | "search")
                || events_readiness::module_readiness_contract(module.slug(), None).is_some()
            {
                host_backed_modules.push(module.slug());
                continue;
            }
            let criticality = if CRITICAL_MODULES.contains(&module.slug()) {
                DependencyCriticality::Critical
            } else {
                DependencyCriticality::NonCritical
            };
            let name = format!("module:{}", module.slug());
            let module = module.clone();
            pending.push(PendingReadinessCheck::guarded(
                &circuits,
                name,
                "module",
                criticality,
                move || async move {
                    match module.health().await {
                        HealthStatus::Healthy => Ok(()),
                        HealthStatus::Degraded => Err("module reported degraded".to_string()),
                        HealthStatus::Unhealthy => Err("module reported unhealthy".to_string()),
                    }
                },
            ));
        }
    } else {
        module_checks.push(ReadinessCheck {
            name: "module_runtime".to_string(),
            kind: "module",
            criticality: DependencyCriticality::NonCritical,
            status: ReadinessStatus::Ok,
            latency_ms: 0,
            reason: Some("registry_only host mode skips module health gating".to_string()),
        });
    }

    finish_readiness_checks(
        &ctx,
        profile,
        checks,
        module_checks,
        pending,
        &host_backed_modules,
        deadline,
    )
    .await
}

fn pending_storage_check(
    circuits: &ReadinessCircuitRegistry,
    ctx: ServerRuntimeContext,
) -> PendingReadinessCheck {
    // The storage probe separately bounds admission, write/read and cleanup.
    // The standard two-second timer could publish a failure while a healthy
    // owned probe was still verifying deletion of its staging object.
    PendingReadinessCheck::guarded_with_own_budget(
        circuits,
        "storage",
        "dependency",
        DependencyCriticality::NonCritical,
        move || async move { crate::services::storage_health_probe::check_storage_backend(&ctx).await },
    )
}

async fn finish_readiness_checks(
    ctx: &ServerRuntimeContext,
    profile: ReadinessProfile,
    mut checks: Vec<ReadinessCheck>,
    mut module_checks: Vec<ReadinessCheck>,
    pending: Vec<PendingReadinessCheck>,
    host_backed_modules: &[&'static str],
    deadline: tokio::time::Instant,
) -> ReadinessResponse {
    for check in run_readiness_checks(pending, deadline).await {
        if check.kind == "module" {
            module_checks.push(check);
        } else {
            checks.push(check);
        }
    }
    // Sample required workers after the awaited dependency checks, not at
    // probe construction. A worker can terminate or lose reconciliation
    // readiness while database, storage or module health I/O is pending.
    if profile.includes_runtime_dependencies() {
        if profile.includes_local_worker_checks() {
            checks.extend(check_runtime_workers(ctx));
        } else {
            checks.push(worker_host_mode_check());
            checks.extend(check_serving_workers(ctx));
        }
    } else {
        // Registry-only normally has no local publisher. If one was composed,
        // its durability bridge is required just as on any other host.
        let forwarder = event_forwarder_snapshot(ctx);
        if forwarder.required {
            checks.push(runtime_worker_check(
                "worker:event_forwarder",
                forwarder.required,
                forwarder.finished,
                ctx.shared_map::<StopHandle, _>(StopHandle::is_stopping)
                    .unwrap_or(false),
            ));
        }
    }

    // Sample the terminal host admission gates after all awaited work and
    // worker observations. Registry-only hosts also honor shutdown.
    if let Some(check) = runtime_bootstrap_check(ctx) {
        checks.push(check);
    }
    if let Some(check) = jwt_cluster_lease_check(ctx) {
        checks.push(check);
    }

    checks.push(runtime_shutdown_check(ctx));

    let active_delivery_profile = ctx
        .shared_map::<Arc<crate::services::event_transport_factory::EventRuntime>, _>(|runtime| {
            runtime.delivery_profile
        });
    module_checks.extend(host_backed_modules.iter().map(|slug| {
        project_host_backed_module(slug, ctx.settings(), active_delivery_profile, &checks)
    }));

    // Stable output is useful to operators and avoids completion-order churn.
    checks.sort_by(|left, right| left.name.cmp(&right.name));
    module_checks.sort_by(|left, right| left.name.cmp(&right.name));
    let status = aggregate_status(&checks, &module_checks);
    let degraded_reasons = collect_reasons(&checks, &module_checks);
    tracing::debug!(?status, "health::ready executed");
    ReadinessResponse {
        status,
        checks,
        modules: module_checks,
        degraded_reasons,
    }
}

/// A delegated module is ready only when its authoritative host evidence is
/// actually present and healthy. Unknown/missing evidence still degrades.
fn project_host_backed_module(
    slug: &str,
    settings: &RustokSettings,
    active_delivery_profile: Option<EventDeliveryProfile>,
    checks: &[ReadinessCheck],
) -> ReadinessCheck {
    let contract = events_readiness::module_readiness_contract(slug, active_delivery_profile);
    if let Some(EventModuleReadiness::Inactive(reason)) = contract {
        return ReadinessCheck {
            name: format!("module:{slug}"),
            kind: "module",
            criticality: DependencyCriticality::NonCritical,
            status: ReadinessStatus::Ok,
            latency_ms: 0,
            reason: Some(reason.to_string()),
        };
    }
    let mut required: Vec<&str> = match contract {
        Some(EventModuleReadiness::Evidence(required)) => required.to_vec(),
        _ => match slug {
            "email" => vec!["email_backend"],
            "search" => vec!["database", "database_schema"],
            _ => vec![],
        },
    };
    if slug == "search" {
        if settings.search.enabled
            && !settings.search.driver.eq_ignore_ascii_case("postgres")
            && !settings.search.driver.eq_ignore_ascii_case("memory")
        {
            required.push("search_backend");
        }
        if settings.features.search_indexing {
            required.push("search_index_lag");
        }
    }
    let failure = required
        .iter()
        .find_map(
            |name| match checks.iter().find(|check| check.name == *name) {
                Some(check) if check.status == ReadinessStatus::Ok => None,
                Some(_) => Some(format!("host readiness check {name} is not ok")),
                None => Some(format!("host readiness check {name} is missing")),
            },
        )
        .or_else(|| {
            required
                .is_empty()
                .then(|| "module has no host readiness contract".into())
        });
    ReadinessCheck {
        name: format!("module:{slug}"),
        kind: "module",
        criticality: DependencyCriticality::NonCritical,
        status: if failure.is_some() {
            ReadinessStatus::Degraded
        } else {
            ReadinessStatus::Ok
        },
        latency_ms: 0,
        reason: failure,
    }
}

async fn run_readiness_checks(
    mut pending: Vec<PendingReadinessCheck>,
    deadline: tokio::time::Instant,
) -> Vec<ReadinessCheck> {
    // Critical checks should not queue behind optional work when all slots
    // are occupied. Response ordering is determined after aggregation.
    pending.sort_by_key(|check| check.timeout.criticality == DependencyCriticality::NonCritical);
    let (mut unfinished, futures): (Vec<_>, Vec<_>) = pending
        .into_iter()
        .map(|check| (Some(check.timeout), check.future))
        .unzip();
    let mut finished = Vec::with_capacity(unfinished.len());
    {
        let mut waiting = futures.into_iter().enumerate();
        let mut active = stream::FuturesUnordered::new();
        for (index, future) in waiting.by_ref().take(READINESS_CONCURRENCY) {
            active.push(indexed_readiness_check(index, future));
        }
        let expiry = tokio::time::sleep_until(deadline);
        tokio::pin!(expiry);
        loop {
            if tokio::time::Instant::now() >= deadline {
                break;
            }
            tokio::select! {
                biased;
                _ = &mut expiry => break,
                outcome = active.next() => match outcome {
                    Some((index, check)) => {
                        unfinished[index] = None;
                        finished.push(check);
                        if let Some((index, future)) = waiting.next() {
                            active.push(indexed_readiness_check(index, future));
                        }
                    }
                    None => break,
                },
            }
        }
        // Drop active and queued futures before the post-I/O host checks.
    }
    let timed_out = unfinished.iter().filter(|check| check.is_some()).count();
    if timed_out > 0 {
        tracing::warn!(timed_out, "readiness probe exceeded its deadline");
    }
    finished.extend(unfinished.into_iter().flatten());
    finished
}

async fn indexed_readiness_check(
    index: usize,
    check: BoxFuture<'static, ReadinessCheck>,
) -> (usize, ReadinessCheck) {
    (index, check.await)
}

fn marketplace_provider_check(ctx: &ServerRuntimeContext) -> ReadinessCheck {
    use crate::services::marketplace_catalog::{
        MarketplaceProviderHealthStatus, SharedMarketplaceCatalogService,
    };

    let started_at = Instant::now();
    let Some(catalog) = ctx.shared_get::<SharedMarketplaceCatalogService>() else {
        return ReadinessCheck {
            name: "marketplace_providers".to_string(),
            kind: "dependency",
            criticality: DependencyCriticality::NonCritical,
            status: ReadinessStatus::Degraded,
            latency_ms: started_at.elapsed().as_millis(),
            reason: Some("marketplace provider composition is unavailable".to_string()),
        };
    };
    let degraded = catalog
        .0
        .remote_provider_health()
        .filter(|snapshot| {
            matches!(
                snapshot.status,
                MarketplaceProviderHealthStatus::Unknown
                    | MarketplaceProviderHealthStatus::Degraded
            )
        })
        .map(|snapshot| {
            format!(
                "{}={:?}(failures={})",
                snapshot.provider, snapshot.status, snapshot.consecutive_failures
            )
            .to_lowercase()
        })
        .collect::<Vec<_>>();

    ReadinessCheck {
        name: "marketplace_providers".to_string(),
        kind: "dependency",
        criticality: DependencyCriticality::NonCritical,
        status: if degraded.is_empty() {
            ReadinessStatus::Ok
        } else {
            ReadinessStatus::Degraded
        },
        latency_ms: started_at.elapsed().as_millis(),
        reason: (!degraded.is_empty()).then(|| degraded.join(", ")),
    }
}

/// GET /health/runtime - Runtime guardrail snapshot for operators
/// Requires host-global read authority.
#[utoipa::path(
    get,
    path = "/health/runtime",
    tag = "health",
    security(("host_authority" = [])),
    responses(
        (status = 200, description = "Runtime guardrail snapshot", body = RuntimeGuardrailSnapshot),
        (status = 403, description = "Host read authority is required")
    )
)]
pub async fn runtime(
    State(ctx): State<ServerRuntimeContext>,
    _authority: HostAuthorityContext,
) -> Result<Response> {
    tracing::debug!("health::runtime entry");
    let snapshot = collect_runtime_guardrail_snapshot(&ctx).await;
    Ok(json_response(snapshot))
}

/// GET /health/modules - Module health aggregation
/// Requires host-global read authority.
#[utoipa::path(
    get,
    path = "/health/modules",
    tag = "health",
    security(("host_authority" = [])),
    responses(
        (status = 200, description = "Module health statuses", body = ModulesHealthResponse),
        (status = 403, description = "Host read authority is required")
    )
)]
pub async fn modules(
    Extension(registry): Extension<ModuleRegistry>,
    _authority: HostAuthorityContext,
) -> Result<Response> {
    tracing::debug!("health::modules entry");
    let deadline = tokio::time::Instant::now() + READINESS_TIMEOUT;
    Ok(json_response(
        collect_module_health(&registry, deadline).await,
    ))
}

async fn collect_module_health(
    registry: &ModuleRegistry,
    deadline: tokio::time::Instant,
) -> ModulesHealthResponse {
    let modules: Vec<Arc<dyn RusToKModule>> = registry.modules().cloned().collect();
    let mut modules = modules.into_iter();
    let mut modules_health = Vec::with_capacity(modules.len());
    let mut any_unhealthy = false;
    let mut any_degraded = false;

    // A module's I/O must not hide the rest of the operator dashboard. Give
    // each probe a bounded slot and never start queued work after the deadline.
    let mut probes = stream::FuturesUnordered::new();
    for module in modules.by_ref().take(READINESS_CONCURRENCY) {
        probes.push(probe_module_health(module, deadline));
    }

    while let Some((module, health)) = probes.next().await {
        if let Some(next) = modules.next() {
            probes.push(probe_module_health(next, deadline));
        }
        let status_str = match health {
            HealthStatus::Healthy => "healthy",
            HealthStatus::Degraded => {
                any_degraded = true;
                "degraded"
            }
            HealthStatus::Unhealthy => {
                any_unhealthy = true;
                "unhealthy"
            }
        };

        modules_health.push(ModuleHealth {
            slug: module.slug().to_string(),
            name: module.name().to_string(),
            status: status_str.to_string(),
        });
    }

    modules_health.sort_unstable_by(|left, right| left.slug.cmp(&right.slug));
    ModulesHealthResponse {
        status: resolve_modules_health_status(any_unhealthy, any_degraded),
        modules: modules_health,
    }
}

async fn probe_module_health(
    module: Arc<dyn RusToKModule>,
    deadline: tokio::time::Instant,
) -> (Arc<dyn RusToKModule>, HealthStatus) {
    let now = tokio::time::Instant::now();
    let health = if now >= deadline {
        HealthStatus::Degraded
    } else {
        tokio::time::timeout_at(deadline.min(now + HEALTH_CHECK_TIMEOUT), module.health())
            .await
            .unwrap_or(HealthStatus::Degraded)
    };
    (module, health)
}

fn resolve_modules_health_status(any_unhealthy: bool, any_degraded: bool) -> &'static str {
    if any_unhealthy {
        "unhealthy"
    } else if any_degraded {
        "degraded"
    } else {
        "ok"
    }
}

async fn check_database(db: &DatabaseConnection) -> std::result::Result<(), String> {
    db.execute_unprepared("SELECT 1")
        .await
        .map(|_| ())
        .map_err(|_| "database connectivity check failed".to_string())
}

async fn check_required_database_schema(
    ctx: &ServerRuntimeContext,
    settings: &RustokSettings,
) -> std::result::Result<(), String> {
    let events = if settings.runtime.is_registry_only() {
        let writer = ctx.shared_get::<Arc<dyn rustok_core::events::EventTransport>>();
        EventStorageReadiness::for_registry_writer(writer.as_deref())?
    } else {
        EventStorageReadiness::for_profile(
            EventDeliverySettingsService::active_profile(ctx),
            EventSchemaScope::Serving,
        )
    };
    let backend = ctx.db().get_database_backend();
    for table in ["tenants", "users"] {
        let stmt = Statement::from_string(backend, format!("SELECT 1 FROM {table} LIMIT 1"));
        if ctx.db().execute_raw(stmt).await.is_err() {
            return Err(format!("required table `{table}` is unavailable"));
        }
    }
    events.check(ctx.db()).await?;
    if !settings.runtime.is_registry_only() && settings.features.search_indexing {
        let stmt = Statement::from_string(backend, "SELECT 1 FROM search_documents LIMIT 1");
        if ctx.db().execute_raw(stmt).await.is_err() {
            return Err("required table `search_documents` is unavailable".into());
        }
    }
    Ok(())
}

#[cfg(test)]
fn required_database_schema_tables(
    settings: &RustokSettings,
    profile: EventDeliveryProfile,
) -> Vec<&'static str> {
    let mut required_tables = vec!["tenants", "users"];
    let scope = if settings.runtime.is_registry_only() {
        EventSchemaScope::RegistryWriter
    } else {
        EventSchemaScope::Serving
    };
    required_tables
        .extend_from_slice(EventStorageReadiness::for_profile(profile, scope).required_tables());
    if !settings.runtime.is_registry_only() && settings.features.search_indexing {
        required_tables.push("search_documents");
    }
    required_tables
}

// The HTTP catalog refuses a static fallback when its governance owner is
// unavailable. A registry-only host must not advertise readiness without
// that schema. Other HTTP hosts can continue serving independent surfaces.
const REGISTRY_CATALOG_SCHEMA_TABLES: &[&str] = &[
    "registry_module_releases",
    "registry_module_release_artifacts",
    "registry_publish_platform_admissions",
    "registry_module_release_translations",
];

async fn check_registry_catalog_schema(
    db: &DatabaseConnection,
    registry_only: bool,
) -> std::result::Result<(), String> {
    let backend = db.get_database_backend();
    let composition = (!registry_only).then_some("platform_state");
    for table in composition
        .into_iter()
        .chain(REGISTRY_CATALOG_SCHEMA_TABLES.iter().copied())
    {
        let stmt = Statement::from_string(backend, format!("SELECT 1 FROM {table} LIMIT 1"));
        if db.execute_raw(stmt).await.is_err() {
            return Err(format!("required catalog table `{table}` is unavailable"));
        }
    }
    Ok(())
}

fn cache_recovery_readiness_reason(pending_generations: usize) -> String {
    format!("cache recovery is incomplete ({pending_generations} generations pending)")
}

async fn check_cache_backend(ctx: &ServerRuntimeContext) -> std::result::Result<(), String> {
    use rustok_cache::CacheService;

    let Some(cache) = ctx.shared_get::<CacheService>() else {
        return Ok(()); // not configured — skip
    };
    let report = cache.health().await;
    if report.is_healthy() {
        Ok(())
    } else if report.is_connected() {
        // Redis answered but recovery is incomplete. The two causes lead to different operator
        // actions, so the readiness payload must not report a transport outage.
        Err(cache_recovery_readiness_reason(
            report.redis_recovery_pending,
        ))
    } else {
        Err("cache backend is unhealthy".to_string())
    }
}

async fn check_tenant_invalidation_listener(
    ctx: &ServerRuntimeContext,
) -> std::result::Result<(), String> {
    let snapshot = tenant_invalidation_listener_snapshot(ctx).await;

    match snapshot.status {
        TenantInvalidationListenerStatus::Disabled | TenantInvalidationListenerStatus::Healthy => {
            Ok(())
        }
        TenantInvalidationListenerStatus::Starting => {
            Err("tenant invalidation listener is starting".to_string())
        }
        TenantInvalidationListenerStatus::Degraded => {
            Err("tenant invalidation listener is degraded".to_string())
        }
    }
}

async fn check_event_transport(ctx: &ServerRuntimeContext) -> std::result::Result<(), String> {
    let runtime = ctx
        .shared_get::<Arc<crate::services::event_transport_factory::EventRuntime>>()
        .ok_or_else(|| "Events runtime is not initialized".to_string())?;
    crate::services::app_lifecycle::event_transport_readiness(ctx, &runtime).await
}

// Lag is derived from signed database/time values, whereas configured
// thresholds are u64. Never wrap a large valid threshold into a negative i64.
fn lag_exceeds_threshold(lag_seconds: i64, threshold_seconds: u64) -> bool {
    lag_seconds.max(0) as u64 > threshold_seconds
}

async fn check_delivery_lag(probe: &DeliveryLagProbe) -> ReadinessCheck {
    let started_at = Instant::now();
    let reason = probe.check().await.err();
    ReadinessCheck {
        name: probe.name().to_string(),
        kind: "lag",
        criticality: DependencyCriticality::NonCritical,
        status: if reason.is_some() {
            ReadinessStatus::Degraded
        } else {
            ReadinessStatus::Ok
        },
        latency_ms: started_at.elapsed().as_millis(),
        reason,
    }
}

async fn check_search_index_lag(
    ctx: &ServerRuntimeContext,
    settings: &RustokSettings,
) -> ReadinessCheck {
    let started_at = Instant::now();
    let threshold = settings.readiness.search_max_lag_seconds;
    let backend = ctx.db().get_database_backend();
    let stmt = Statement::from_string(backend, search_index_lag_query(backend).to_string());

    let (status, reason) = match ctx.db().query_one_raw(stmt).await {
        Ok(Some(row)) => {
            let lag_seconds = match row.try_get::<Option<i64>>("", "max_lag_seconds") {
                Ok(Some(value)) => value.max(0),
                Ok(None) | Err(_) => {
                    return ReadinessCheck {
                        name: "search_index_lag".to_string(),
                        kind: "lag",
                        criticality: DependencyCriticality::NonCritical,
                        status: ReadinessStatus::Degraded,
                        latency_ms: started_at.elapsed().as_millis(),
                        reason: Some("search lag check failed".to_string()),
                    };
                }
            };
            if lag_exceeds_threshold(lag_seconds, threshold) {
                (
                    ReadinessStatus::Degraded,
                    Some(format!(
                        "search indexing lag {lag_seconds}s exceeds threshold {threshold}s"
                    )),
                )
            } else {
                (ReadinessStatus::Ok, None)
            }
        }
        Ok(None) => (ReadinessStatus::Ok, None),
        Err(error) if is_missing_search_relation_error(&error) => (
            ReadinessStatus::Degraded,
            Some("search_documents relation is not available for lag check".to_string()),
        ),
        Err(_) => (
            ReadinessStatus::Degraded,
            Some("search lag check failed".to_string()),
        ),
    };

    ReadinessCheck {
        name: "search_index_lag".to_string(),
        kind: "lag",
        criticality: DependencyCriticality::NonCritical,
        status,
        latency_ms: started_at.elapsed().as_millis(),
        reason,
    }
}

fn search_index_lag_query(backend: DbBackend) -> &'static str {
    match backend {
        DbBackend::Sqlite => {
            // SQLite parses timestamps at millisecond precision. Integer
            // milliseconds avoid julianday floating-point errors at half seconds.
            r#"
            SELECT
                CASE WHEN COUNT(CASE
                    WHEN julianday(indexed_at) IS NULL OR julianday(updated_at) IS NULL THEN 1
                END) > 0 THEN NULL ELSE CAST(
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
                ) END AS max_lag_seconds
            FROM search_documents
            "#
        }
        _ => {
            r#"
            SELECT COALESCE(MAX(GREATEST(EXTRACT(EPOCH FROM (updated_at - indexed_at)), 0)), 0)::bigint AS max_lag_seconds
            FROM search_documents
            "#
        }
    }
}

fn is_missing_search_relation_error(error: &sea_orm::DbErr) -> bool {
    let message = error.to_string().to_ascii_lowercase();
    message.contains("no such table")
        || message.contains("undefinedtable")
        || message.contains("relation") && message.contains("does not exist")
}

fn jwt_cluster_lease_check(ctx: &ServerRuntimeContext) -> Option<ReadinessCheck> {
    // The HTTP host always registers this read-only handle. Embedded/test
    // contexts without cluster-managed Auth have no such dependency.
    let lease = ctx.shared_get::<rustok_auth::JwtLeaseReadiness>()?;
    let ready = lease.is_ready();
    Some(ReadinessCheck {
        name: "jwt_cluster_lease".to_string(),
        kind: "runtime",
        criticality: DependencyCriticality::Critical,
        status: if ready {
            ReadinessStatus::Ok
        } else {
            ReadinessStatus::Unhealthy
        },
        latency_ms: 0,
        reason: (!ready).then(|| "JWT cluster lease unavailable".to_string()),
    })
}

fn runtime_shutdown_check(ctx: &ServerRuntimeContext) -> ReadinessCheck {
    let stopping = ctx
        .shared_map::<StopHandle, _>(StopHandle::is_stopping)
        .unwrap_or(false)
        || ctx
            .shared_map::<crate::services::stop_handle::HttpShutdown, _>(
                crate::services::stop_handle::HttpShutdown::is_stopping,
            )
            .unwrap_or(false);
    ReadinessCheck {
        name: "runtime_shutdown".to_string(),
        kind: "runtime",
        criticality: DependencyCriticality::Critical,
        status: if stopping {
            ReadinessStatus::Unhealthy
        } else {
            ReadinessStatus::Ok
        },
        latency_ms: 0,
        reason: stopping.then(|| "host shutdown has been requested".to_string()),
    }
}

fn runtime_bootstrap_check(ctx: &ServerRuntimeContext) -> Option<ReadinessCheck> {
    let reason = crate::services::server_bootstrap::bootstrap_readiness_failure(ctx)?;
    Some(ReadinessCheck {
        name: "runtime_bootstrap".to_string(),
        kind: "runtime",
        criticality: DependencyCriticality::Critical,
        status: ReadinessStatus::Unhealthy,
        latency_ms: 0,
        reason: Some(reason.to_string()),
    })
}

fn worker_host_mode_check() -> ReadinessCheck {
    ReadinessCheck {
        name: "worker_host_mode".to_string(),
        kind: "runtime",
        criticality: DependencyCriticality::NonCritical,
        status: ReadinessStatus::Ok,
        latency_ms: 0,
        reason: Some(
            "surface host mode does not run general background workers; serving workers are still checked"
                .to_string(),
        ),
    }
}

fn check_runtime_workers(ctx: &ServerRuntimeContext) -> Vec<ReadinessCheck> {
    let stop_requested = ctx
        .shared_map::<StopHandle, _>(StopHandle::is_stopping)
        .unwrap_or(false);
    runtime_worker_snapshots(ctx)
        .into_iter()
        .map(|worker| {
            runtime_worker_check(
                &format!("worker:{}", worker.name),
                worker.required,
                worker.finished,
                stop_requested,
            )
        })
        .collect()
}

fn check_serving_workers(ctx: &ServerRuntimeContext) -> Vec<ReadinessCheck> {
    let stop_requested = ctx
        .shared_map::<StopHandle, _>(StopHandle::is_stopping)
        .unwrap_or(false);

    serving_runtime_worker_snapshots(ctx)
        .into_iter()
        .map(|worker| {
            runtime_worker_check(
                &format!("worker:{}", worker.name),
                worker.required,
                worker.finished,
                stop_requested,
            )
        })
        .collect()
}

fn runtime_worker_check(
    name: &str,
    required: bool,
    handle_finished: Option<bool>,
    stop_requested: bool,
) -> ReadinessCheck {
    let lifecycle_state = RuntimeWorkerLifecycleState::from_worker_snapshot(
        required,
        handle_finished,
        stop_requested,
    );
    let criticality = if required {
        DependencyCriticality::Critical
    } else {
        DependencyCriticality::NonCritical
    };
    let status = match (criticality, lifecycle_state) {
        (_, RuntimeWorkerLifecycleState::Ready) => ReadinessStatus::Ok,
        (DependencyCriticality::Critical, RuntimeWorkerLifecycleState::Starting)
        | (DependencyCriticality::Critical, RuntimeWorkerLifecycleState::Stopping)
        | (DependencyCriticality::Critical, RuntimeWorkerLifecycleState::Failed) => {
            ReadinessStatus::Unhealthy
        }
        _ => ReadinessStatus::Degraded,
    };
    let reason = match (required, lifecycle_state) {
        (false, RuntimeWorkerLifecycleState::Ready) => {
            Some("worker disabled by runtime settings".to_string())
        }
        (_, RuntimeWorkerLifecycleState::Starting) => {
            Some("required worker lifecycle state is starting; handle is missing".to_string())
        }
        (_, RuntimeWorkerLifecycleState::Stopping) => {
            Some("worker lifecycle state is stopping".to_string())
        }
        (_, RuntimeWorkerLifecycleState::Failed) => Some(
            "required worker lifecycle state is failed; task stopped or supervisor is not ready"
                .to_string(),
        ),
        (_, RuntimeWorkerLifecycleState::Degraded) => {
            Some("worker lifecycle state is degraded".to_string())
        }
        (_, RuntimeWorkerLifecycleState::Ready) => None,
    };

    ReadinessCheck {
        name: name.to_string(),
        kind: "worker",
        criticality,
        status,
        latency_ms: 0,
        reason,
    }
}

fn email_backend_disabled_check(settings: &RustokSettings) -> Option<ReadinessCheck> {
    let reason = match settings.email.provider {
        EmailProvider::None => "email provider disabled by configuration",
        EmailProvider::Smtp if !settings.email.enabled => {
            "smtp email provider disabled by configuration"
        }
        EmailProvider::Smtp => return None,
    };

    Some(ReadinessCheck {
        name: "email_backend".to_string(),
        kind: "dependency",
        criticality: DependencyCriticality::NonCritical,
        status: ReadinessStatus::Degraded,
        latency_ms: 0,
        reason: Some(reason.to_string()),
    })
}

async fn check_rate_limit_backend(
    ctx: &ServerRuntimeContext,
    namespace: RateLimitNamespace,
) -> std::result::Result<(), String> {
    let name = namespace.as_str();
    let limiter = namespace
        .resolve(ctx)
        .ok_or_else(|| format!("{name} rate limiter not initialized in shared_store"))?;
    limiter
        .check_backend_health()
        .await
        .map_err(|_| format!("{name} rate-limit backend check failed"))
}

async fn check_runtime_guardrails(ctx: &ServerRuntimeContext) -> ReadinessCheck {
    let started_at = Instant::now();
    let snapshot = collect_runtime_guardrail_snapshot(ctx).await;
    let (criticality, status) = match snapshot.status {
        RuntimeGuardrailStatus::Ok => (DependencyCriticality::NonCritical, ReadinessStatus::Ok),
        RuntimeGuardrailStatus::Degraded => (
            DependencyCriticality::NonCritical,
            ReadinessStatus::Degraded,
        ),
        RuntimeGuardrailStatus::Critical => {
            (DependencyCriticality::Critical, ReadinessStatus::Unhealthy)
        }
    };

    ReadinessCheck {
        name: "runtime_guardrails".to_string(),
        kind: "guardrail",
        criticality,
        status,
        latency_ms: started_at.elapsed().as_millis(),
        reason: (!snapshot.reasons.is_empty()).then(|| {
            format!(
                "rollout={:?}; observed={:?}; {}",
                snapshot.rollout,
                snapshot.observed_status,
                snapshot.reasons.join("; ")
            )
        }),
    }
}

async fn run_guarded_check<F, Fut>(
    circuits: &ReadinessCircuitRegistry,
    name: &str,
    criticality: DependencyCriticality,
    kind: &'static str,
    check_fn: F,
) -> ReadinessCheck
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = std::result::Result<(), String>>,
{
    let started_at = Instant::now();
    let circuit = circuits.circuit(name);
    let observed_sequence = circuit.observation_sequence();
    // Each dependency has a separate async lock. Keep it through the bounded
    // check and state update, not just admission: old results cannot overwrite
    // a newer circuit state. Dropping a cancelled future releases the guard
    // without publishing an observation or resetting an expired open circuit.
    let mut state = circuit.state.lock().await;
    if let Some(remaining) = state.open_for(Instant::now()) {
        return ReadinessCheck {
            name: name.to_string(),
            kind,
            criticality,
            status: status_for_failure(criticality),
            latency_ms: started_at.elapsed().as_millis(),
            reason: Some(format!("circuit open for {}ms", remaining.as_millis())),
        };
    }

    // Only reuse a result published since this probe started waiting.
    // Comparing observation sequences avoids ambiguous equal clock ticks.
    // A cancelled leader never publishes a result or advances the sequence.
    let result = if let Some(result) = &state.last_observation
        && circuit.observation_sequence() != observed_sequence
    {
        result.clone()
    } else {
        let result = check_fn().await;
        circuit.record_observation(&mut state, name, result.clone());
        result
    };

    let (status, reason) = match result {
        Ok(()) => (ReadinessStatus::Ok, None),
        Err(reason) => (status_for_failure(criticality), Some(reason)),
    };
    ReadinessCheck {
        name: name.to_string(),
        kind,
        criticality,
        status,
        latency_ms: started_at.elapsed().as_millis(),
        reason,
    }
}

fn status_for_failure(criticality: DependencyCriticality) -> ReadinessStatus {
    match criticality {
        DependencyCriticality::Critical => ReadinessStatus::Unhealthy,
        DependencyCriticality::NonCritical => ReadinessStatus::Degraded,
    }
}

fn readiness_details_authorized() -> bool {
    crate::host_authority::current_host_authority()
        .is_some_and(|authority| authority.allows(HostAuthority::Read))
}

fn redact_readiness_details(
    mut response: ReadinessResponse,
    include_details: bool,
) -> ReadinessResponse {
    if !include_details {
        response.checks.clear();
        response.modules.clear();
        response.degraded_reasons.clear();
    }
    response
}

fn readiness_http_status(status: ReadinessStatus) -> StatusCode {
    match status {
        ReadinessStatus::Ok | ReadinessStatus::Degraded => StatusCode::OK,
        ReadinessStatus::Unhealthy => StatusCode::SERVICE_UNAVAILABLE,
    }
}

fn aggregate_status(checks: &[ReadinessCheck], modules: &[ReadinessCheck]) -> ReadinessStatus {
    let all = checks.iter().chain(modules.iter());

    if all.clone().any(|check| {
        check.criticality == DependencyCriticality::Critical
            && check.status == ReadinessStatus::Unhealthy
    }) {
        return ReadinessStatus::Unhealthy;
    }

    if all.clone().any(|check| check.status != ReadinessStatus::Ok) {
        return ReadinessStatus::Degraded;
    }

    ReadinessStatus::Ok
}

fn collect_reasons(checks: &[ReadinessCheck], modules: &[ReadinessCheck]) -> Vec<String> {
    checks
        .iter()
        .chain(modules.iter())
        .filter_map(|check| {
            check
                .reason
                .as_ref()
                .map(|reason| format!("{} ({:?}): {}", check.name, check.criticality, reason))
        })
        .collect()
}

fn pending_search_backend_check(
    circuits: &ReadinessCircuitRegistry,
    search: &crate::common::settings::SearchSettings,
) -> Option<PendingReadinessCheck> {
    if !search.enabled
        || search.driver.eq_ignore_ascii_case("postgres")
        || search.driver.eq_ignore_ascii_case("memory")
    {
        return None;
    }

    let url = search.url.clone();
    Some(PendingReadinessCheck::guarded(
        circuits,
        "search_backend",
        "dependency",
        DependencyCriticality::NonCritical,
        move || async move {
            let (host, port) = parse_host_port(&url)?;
            TcpStream::connect((host.as_str(), port))
                .await
                .map(|_| ())
                .map_err(|_| "search backend connection failed".to_string())
        },
    ))
}

fn parse_host_port(raw: &str) -> std::result::Result<(String, u16), String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("search backend URL is empty or invalid".to_string());
    }

    // Accept a bare authority for legacy configuration, but parse the resulting
    // URL as a whole. Splitting on '/' misses '?' and '#' and treats malformed
    // authorities (including stray IPv6 colons) as hostnames.
    let candidate = if raw.contains("://") {
        raw.to_string()
    } else {
        format!("http://{raw}")
    };
    let parsed =
        url::Url::parse(&candidate).map_err(|_| "search backend URL is invalid".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("search backend URL has an unsupported scheme".to_string());
    }
    let host = match parsed.host() {
        Some(url::Host::Domain(host)) => host.to_string(),
        Some(url::Host::Ipv4(host)) => host.to_string(),
        Some(url::Host::Ipv6(host)) => host.to_string(),
        None => return Err("search backend URL contains an invalid host".to_string()),
    };
    let port = parsed
        .port_or_known_default()
        .ok_or_else(|| "search backend URL contains an invalid port".to_string())?;
    if port == 0 {
        return Err("search backend URL contains an invalid port".to_string());
    }
    Ok((host, port))
}

pub fn router() -> crate::routes::ServerRouter {
    axum::Router::new()
        .route("/health", get(health))
        .route("/health/live", get(live))
        .route("/health/ready", get(ready))
        .route("/health/runtime", get(runtime))
        .route("/health/modules", get(modules))
        .merge(super::jwt_access_status::router())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::middleware::tenant::TenantInvalidationListenerSnapshot;

    #[tokio::test]
    async fn cluster_lease_is_critical_in_every_host_mode() {
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = crate::common::settings::RuntimeHostMode::RegistryOnly;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);
        assert!(jwt_cluster_lease_check(&ctx).is_none());
        let (_, publisher) = crate::auth::test_auth_config(
            "lease-readiness-test-root-at-least-32-bytes".to_string(),
        )
        .into_cluster_jwt(1)
        .unwrap();
        ctx.shared_insert(publisher.lease_readiness().unwrap());
        let response = collect_readiness(ctx, ModuleRegistry::new()).await;
        let lease = response
            .checks
            .iter()
            .find(|check| check.name == "jwt_cluster_lease")
            .unwrap();
        assert_eq!(lease.criticality, DependencyCriticality::Critical);
        assert_eq!(lease.status, ReadinessStatus::Unhealthy);
        assert_eq!(
            readiness_http_status(response.status),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }

    #[tokio::test]
    async fn readiness_rejects_http_drain_before_workers_stop() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let workers = StopHandle::ensure(&ctx);
        crate::services::stop_handle::HttpShutdown::ensure(&ctx)
            .begin()
            .await;
        assert!(!workers.is_stopping());
        assert_eq!(
            runtime_shutdown_check(&ctx).status,
            ReadinessStatus::Unhealthy
        );
    }

    #[tokio::test]
    async fn registry_only_readiness_rejects_shutdown_without_background_workers() {
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = crate::common::settings::RuntimeHostMode::RegistryOnly;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);

        let before = runtime_shutdown_check(&ctx);
        assert_eq!(before.criticality, DependencyCriticality::Critical);
        assert_eq!(before.status, ReadinessStatus::Ok);

        StopHandle::ensure(&ctx).stop().await;
        let response = collect_readiness(ctx, ModuleRegistry::new()).await;
        let shutdown = response
            .checks
            .iter()
            .find(|check| check.name == "runtime_shutdown")
            .expect("all host modes must have a shutdown readiness check");
        assert_eq!(shutdown.status, ReadinessStatus::Unhealthy);
        assert_eq!(response.status, ReadinessStatus::Unhealthy);
        assert_eq!(
            readiness_http_status(response.status),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }

    #[test]
    fn runtime_worker_readiness_uses_one_canonical_check_per_worker() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let checks = check_runtime_workers(&ctx);
        let mut names = std::collections::HashSet::new();

        for check in &checks {
            assert!(
                names.insert(check.name.as_str()),
                "duplicate readiness check name: {}",
                check.name
            );
        }

        for name in [
            "worker:outbox_relay",
            "worker:outbox_retention",
            "worker:remote_executor_reaper",
            "worker:field_definition_cache_generation",
        ] {
            assert_eq!(
                checks.iter().filter(|check| check.name == name).count(),
                1,
                "{name} must have exactly one canonical readiness check"
            );
        }

        #[cfg(feature = "mod-seo")]
        {
            for name in [
                "worker:seo_bulk",
                "worker:seo_sitemap",
                "worker:seo_index_repair",
                "worker:seo_redirect_cache_reconciliation",
            ] {
                assert_eq!(
                    checks.iter().filter(|check| check.name == name).count(),
                    1,
                    "{name} must have exactly one canonical readiness check"
                );
            }
            assert!(
                !checks
                    .iter()
                    .any(|check| check.name == "worker:seo_bulk_worker"),
                "SEO readiness must use the configured canonical worker checks"
            );
        }
    }

    #[cfg(feature = "mod-product")]
    #[test]
    fn elected_product_consumer_without_handle_is_critical() {
        use crate::services::product_index_refresh_worker::ProductIndexRefreshWorkerHandle;
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = crate::common::settings::RuntimeHostMode::Worker;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);
        let check = || {
            check_runtime_workers(&ctx)
                .into_iter()
                .find(|check| check.name == "worker:product_index_refresh")
                .unwrap()
        };
        assert_eq!(check().criticality, DependencyCriticality::NonCritical);
        ctx.require_runtime_worker::<ProductIndexRefreshWorkerHandle>();
        let required = check();
        assert_eq!(required.criticality, DependencyCriticality::Critical);
        assert_eq!(required.status, ReadinessStatus::Unhealthy);
        assert!(
            required
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("missing"))
        );
    }

    #[test]
    fn event_forwarder_readiness_follows_event_bus_composition() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let check = || {
            check_runtime_workers(&ctx)
                .into_iter()
                .find(|check| check.name == "worker:event_forwarder")
                .expect("event-forwarder readiness check")
        };

        let before_bus = check();
        assert_eq!(before_bus.criticality, DependencyCriticality::NonCritical);
        assert_eq!(before_bus.status, ReadinessStatus::Ok);

        ctx.shared_insert(crate::services::event_bus::SharedEventBus(
            std::sync::Arc::new(rustok_core::EventBus::new()),
        ));

        let missing_forwarder = check();
        assert_eq!(
            missing_forwarder.criticality,
            DependencyCriticality::Critical
        );
        assert_eq!(missing_forwarder.status, ReadinessStatus::Unhealthy);
        assert!(
            missing_forwarder
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("missing")),
            "a composed event bus without its forwarder must fail readiness"
        );
    }

    #[tokio::test]
    async fn composed_event_forwarder_is_required_on_every_host_mode() {
        use crate::common::settings::RuntimeHostMode;
        for host_mode in [
            RuntimeHostMode::Full,
            RuntimeHostMode::Worker,
            RuntimeHostMode::Api,
            RuntimeHostMode::AdminSsr,
            RuntimeHostMode::StorefrontSsr,
            RuntimeHostMode::RegistryOnly,
        ] {
            let mut settings = RustokSettings::default();
            settings.runtime.host_mode = host_mode;
            let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);
            let profile = ReadinessProfile::from_settings(ctx.settings());
            ctx.shared_insert(crate::services::event_bus::SharedEventBus(Arc::new(
                rustok_core::EventBus::new(),
            )));
            let readiness = finish_readiness_checks(
                &ctx,
                profile,
                vec![],
                vec![],
                vec![],
                &[],
                tokio::time::Instant::now() + Duration::from_secs(1),
            )
            .await;
            let checks: Vec<_> = readiness
                .checks
                .iter()
                .filter(|check| check.name == "worker:event_forwarder")
                .collect();
            assert_eq!(checks.len(), 1, "{host_mode:?}");
            assert_eq!(checks[0].criticality, DependencyCriticality::Critical);
            assert_eq!(checks[0].status, ReadinessStatus::Unhealthy);
        }
    }

    #[test]
    fn cache_reconciliation_readiness_covers_surface_hosts_without_general_workers() {
        for host_mode in [
            crate::common::settings::RuntimeHostMode::Api,
            crate::common::settings::RuntimeHostMode::AdminSsr,
            crate::common::settings::RuntimeHostMode::StorefrontSsr,
        ] {
            let mut settings = RustokSettings::default();
            settings.runtime.host_mode = host_mode;
            let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);

            let checks = check_serving_workers(&ctx);
            let field_cache = checks
                .iter()
                .find(|check| check.name == "worker:field_definition_cache_generation")
                .expect("field-definition cache reconciliation check");
            assert_eq!(field_cache.criticality, DependencyCriticality::Critical);
            assert_eq!(field_cache.status, ReadinessStatus::Unhealthy);
            assert!(
                field_cache
                    .reason
                    .as_deref()
                    .is_some_and(|reason| reason.contains("missing")),
                "missing field-definition cache reconciler must fail readiness"
            );

            #[cfg(feature = "mod-seo")]
            {
                let seo_cache = checks
                    .iter()
                    .find(|check| check.name == "worker:seo_redirect_cache_reconciliation")
                    .expect("SEO redirect cache reconciliation check");
                assert_eq!(seo_cache.criticality, DependencyCriticality::Critical);
                assert_eq!(seo_cache.status, ReadinessStatus::Unhealthy);
            }
        }
    }

    #[cfg(feature = "mod-comments")]
    #[tokio::test]
    async fn surface_readiness_checks_the_elected_comments_listener() {
        use crate::common::settings::RuntimeHostMode;
        use crate::services::comments_provider_runtime::CommentsTcpListenerTask;

        for host_mode in [
            RuntimeHostMode::Api,
            RuntimeHostMode::AdminSsr,
            RuntimeHostMode::StorefrontSsr,
        ] {
            let mut settings = RustokSettings::default();
            settings.runtime.host_mode = host_mode;
            let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);
            let profile = ReadinessProfile::from_settings(ctx.settings());
            let check = || async {
                finish_readiness_checks(
                    &ctx,
                    profile,
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                    &[],
                    tokio::time::Instant::now() + READINESS_TIMEOUT,
                )
                .await
                .checks
                .into_iter()
                .find(|check| check.name == "worker:comments_tcp_listener")
                .expect("surface hosts must include the Comments listener check")
            };
            let disabled = check().await;
            assert_eq!(disabled.criticality, DependencyCriticality::NonCritical);
            assert_eq!(disabled.status, ReadinessStatus::Ok);

            ctx.require_runtime_worker::<CommentsTcpListenerTask>();
            let missing = check().await;
            assert_eq!(missing.criticality, DependencyCriticality::Critical);
            assert_eq!(missing.status, ReadinessStatus::Unhealthy);
            assert!(
                missing
                    .reason
                    .as_deref()
                    .is_some_and(|reason| reason.contains("missing"))
            );

            let (finish_tx, finish_rx) = tokio::sync::oneshot::channel::<()>();
            let task = tokio::spawn(async move {
                finish_rx.await.expect("release test listener");
            });
            ctx.shared_insert(CommentsTcpListenerTask {
                task,
                shutdown_timeout: Duration::from_secs(1),
            });
            assert_eq!(check().await.status, ReadinessStatus::Ok);
            finish_tx.send(()).expect("live test listener");
            tokio::time::timeout(Duration::from_secs(1), async {
                while ctx.shared_map::<CommentsTcpListenerTask, _>(|task| task.task.is_finished())
                    != Some(true)
                {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("listener exits");
            let failed = check().await;
            assert_eq!(failed.criticality, DependencyCriticality::Critical);
            assert_eq!(
                readiness_http_status(aggregate_status(&[failed], &[])),
                StatusCode::SERVICE_UNAVAILABLE
            );
        }
    }

    #[cfg(feature = "mod-seo")]
    #[test]
    fn seo_redirect_cache_reconciliation_is_not_required_on_worker_hosts() {
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = crate::common::settings::RuntimeHostMode::Worker;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);

        let check = check_serving_workers(&ctx)
            .into_iter()
            .find(|check| check.name == "worker:seo_redirect_cache_reconciliation")
            .expect("SEO redirect cache reconciliation check");
        assert_eq!(check.criticality, DependencyCriticality::NonCritical);
        assert_eq!(check.status, ReadinessStatus::Ok);
        assert!(
            check
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("disabled"))
        );
    }

    #[tokio::test]
    async fn readiness_probes_only_configured_remote_search_and_rejects_a_missing_endpoint() {
        use crate::common::settings::SearchSettings;

        let circuits = ReadinessCircuitRegistry::default();
        let mut search = SearchSettings::default();
        assert!(super::pending_search_backend_check(&circuits, &search).is_none());

        search.enabled = true;
        for local_driver in ["postgres", "memory"] {
            search.driver = local_driver.to_string();
            assert!(super::pending_search_backend_check(&circuits, &search).is_none());
        }

        search.driver = "meilisearch".to_string();
        search.url = "  ".to_string();
        let result = super::pending_search_backend_check(&circuits, &search)
            .expect("enabled remote search schedules a probe")
            .future
            .await;
        assert_eq!(result.status, ReadinessStatus::Degraded);
        assert_eq!(
            result.reason.as_deref(),
            Some("search backend URL is empty or invalid")
        );
    }

    #[tokio::test]
    async fn readiness_includes_the_independent_search_rate_limiter() {
        use crate::middleware::rate_limit::{RateLimitConfig, RateLimiter};

        let db = sea_orm::Database::connect("sqlite::memory:")
            .await
            .expect("in-memory readiness database");
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = crate::common::settings::RuntimeHostMode::Api;
        settings.features.search_indexing = false;
        settings.rate_limit.enabled = true;
        let ctx = ServerRuntimeContext::new(db, settings);

        let response = collect_readiness(ctx.clone(), ModuleRegistry::new()).await;
        let search = response
            .checks
            .iter()
            .find(|check| check.name == "rate_limit:search")
            .expect("readiness must include the search limiter");
        assert_eq!(search.criticality, DependencyCriticality::Critical);
        assert_eq!(search.status, ReadinessStatus::Unhealthy);

        RateLimitNamespace::Search.publish(
            &ctx,
            Arc::new(RateLimiter::new_with_namespace(
                RateLimitConfig::default(),
                "search",
            )),
        );
        assert!(
            check_rate_limit_backend(&ctx, RateLimitNamespace::Search)
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn storage_readiness_follows_host_mode_not_media_feature() {
        use crate::common::settings::RuntimeHostMode;
        use rustok_storage::StorageRuntime;

        for (mode, expected) in [
            (RuntimeHostMode::Api, true),
            (RuntimeHostMode::RegistryOnly, false),
        ] {
            let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
            let mut settings = RustokSettings::default();
            settings.runtime.host_mode = mode;
            settings.features.search_indexing = false;
            settings.rate_limit.enabled = false;
            let ctx = ServerRuntimeContext::new(db, settings);
            if expected {
                ctx.shared_insert(StorageRuntime::in_memory());
            }
            let response = collect_readiness(ctx, ModuleRegistry::new()).await;
            let storage = response.checks.iter().find(|check| check.name == "storage");
            if expected {
                let storage = storage.expect("runtime host must probe shared storage");
                assert_eq!(storage.status, ReadinessStatus::Ok);
                assert_eq!(storage.criticality, DependencyCriticality::NonCritical);
            } else {
                assert!(
                    storage.is_none(),
                    "registry-only host does not initialize storage"
                );
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn storage_readiness_observes_cleanup_within_the_overall_deadline() {
        use object_store::throttle::{ThrottleConfig, ThrottledStore};
        use rustok_storage::StorageRuntime;

        for (delete_delay, expected_status, expected_reason) in [
            (Duration::from_millis(1250), ReadinessStatus::Ok, None),
            (
                Duration::from_secs(3),
                ReadinessStatus::Degraded,
                Some("storage health probe cleanup failed"),
            ),
        ] {
            let ctx = ServerRuntimeContext::new(
                sea_orm::DatabaseConnection::default(),
                RustokSettings::default(),
            );
            let mut storage = StorageRuntime::in_memory();
            storage.objects = Arc::new(ThrottledStore::new(
                storage.objects,
                ThrottleConfig {
                    wait_put_per_call: Duration::from_millis(1250),
                    wait_delete_per_call: delete_delay,
                    ..ThrottleConfig::default()
                },
            ));
            ctx.shared_insert(storage);

            let start = tokio::time::Instant::now();
            let checks = run_readiness_checks(
                vec![pending_storage_check(
                    &ReadinessCircuitRegistry::default(),
                    ctx,
                )],
                start + READINESS_TIMEOUT,
            )
            .await;

            assert_eq!(checks.len(), 1);
            assert_eq!(checks[0].status, expected_status);
            assert_eq!(checks[0].reason.as_deref(), expected_reason);
            assert!(start.elapsed() > HEALTH_CHECK_TIMEOUT);
            assert!(start.elapsed() < READINESS_TIMEOUT);
        }
    }

    #[tokio::test]
    async fn readiness_route_includes_cache_reconciliation_for_surface_hosts() {
        let db = sea_orm::Database::connect("sqlite::memory:")
            .await
            .expect("in-memory readiness database");
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = crate::common::settings::RuntimeHostMode::Api;
        settings.features.search_indexing = false;
        settings.rate_limit.enabled = false;
        let ctx = ServerRuntimeContext::new(db, settings);

        let response = collect_readiness(ctx, ModuleRegistry::new()).await;

        let field_cache = response
            .checks
            .iter()
            .find(|check| check.name == "worker:field_definition_cache_generation")
            .expect("surface readiness must include field-definition cache reconciliation");
        assert_eq!(field_cache.criticality, DependencyCriticality::Critical);
        assert_eq!(field_cache.status, ReadinessStatus::Unhealthy);

        #[cfg(feature = "mod-seo")]
        {
            let seo_cache = response
                .checks
                .iter()
                .find(|check| check.name == "worker:seo_redirect_cache_reconciliation")
                .expect("surface readiness must include SEO redirect cache reconciliation");
            assert_eq!(seo_cache.criticality, DependencyCriticality::Critical);
            assert_eq!(seo_cache.status, ReadinessStatus::Unhealthy);
        }

        assert!(
            response
                .checks
                .iter()
                .any(|check| check.name == "worker_host_mode"),
            "surface hosts must retain the general-worker ownership marker"
        );
    }

    #[tokio::test]
    async fn early_transactional_writer_does_not_make_events_ready() {
        let ctx =
            ServerRuntimeContext::new(DatabaseConnection::default(), RustokSettings::default());
        ctx.shared_insert::<Arc<dyn rustok_core::events::EventTransport>>(Arc::new(
            rustok_outbox::OutboxTransport::new(ctx.db_clone()),
        ));

        assert_eq!(
            super::check_event_transport(&ctx).await,
            Err("Events runtime is not initialized".to_string())
        );
    }

    #[test]
    fn readiness_lag_comparison_handles_full_u64_threshold_range() {
        assert!(lag_exceeds_threshold(10, 9));
        assert!(!lag_exceeds_threshold(10, 10));
        assert!(!lag_exceeds_threshold(-1, 0));
        assert!(!lag_exceeds_threshold(i64::MAX, i64::MAX as u64 + 1));
        assert!(!lag_exceeds_threshold(i64::MAX, u64::MAX));
    }

    #[tokio::test]
    async fn sqlite_outbox_lag_accepts_large_unsigned_thresholds() {
        use rustok_outbox::entity::SysEventStatus;
        use sea_orm::{ActiveModelTrait, ConnectionTrait, Schema, Set};

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let backend = db.get_database_backend();
        db.execute_raw(
            backend.build(
                &Schema::new(backend).create_table_from_entity(rustok_outbox::entity::Entity),
            ),
        )
        .await
        .unwrap();
        rustok_outbox::entity::ActiveModel {
            id: Set(uuid::Uuid::new_v4()),
            tenant_id: Set(None),
            event_type: Set("test.event".to_string()),
            schema_version: Set(1),
            payload: Set(serde_json::json!({})),
            status: Set(SysEventStatus::Pending),
            retry_count: Set(0),
            next_attempt_at: Set(None),
            last_error: Set(None),
            claimed_by: Set(None),
            claimed_at: Set(None),
            created_at: Set(Utc::now() - chrono::Duration::minutes(5)),
            dispatched_at: Set(None),
        }
        .insert(&db)
        .await
        .unwrap();
        let transport = rustok_outbox::OutboxTransport::new(db.clone());
        let strict = DeliveryLagProbe::for_transport(&db, &transport, 1).unwrap();
        let tolerant = DeliveryLagProbe::for_transport(&db, &transport, u64::MAX).unwrap();
        assert_eq!(
            check_delivery_lag(&strict).await.status,
            ReadinessStatus::Degraded
        );
        assert_eq!(
            check_delivery_lag(&tolerant).await.status,
            ReadinessStatus::Ok
        );
    }

    #[tokio::test]
    async fn sqlite_search_lag_uses_rounded_seconds_for_readiness() {
        use sea_orm::ConnectionTrait;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE search_documents (indexed_at TEXT, updated_at TEXT)")
            .await
            .unwrap();
        db.execute_unprepared(
            "INSERT INTO search_documents VALUES ('2024-01-01 00:00:00', '2024-01-01 00:00:10')",
        )
        .await
        .unwrap();
        let mut settings = RustokSettings::default();
        settings.readiness.search_max_lag_seconds = 9;
        let ctx = ServerRuntimeContext::new(db, settings.clone());
        let lagging = check_search_index_lag(&ctx, &settings).await;
        assert_eq!(lagging.status, ReadinessStatus::Degraded);
        assert!(lagging.reason.as_deref().unwrap().contains("lag 10s"));
        settings.readiness.search_max_lag_seconds = 10;
        let within_threshold = check_search_index_lag(&ctx, &settings).await;
        assert_eq!(within_threshold.status, ReadinessStatus::Ok);
        settings.readiness.search_max_lag_seconds = u64::MAX;
        let large_threshold = check_search_index_lag(&ctx, &settings).await;
        assert_eq!(large_threshold.status, ReadinessStatus::Ok);
    }

    #[tokio::test]
    async fn sqlite_search_lag_with_invalid_timestamp_degrades_readiness() {
        use sea_orm::ConnectionTrait;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE search_documents (indexed_at TEXT, updated_at TEXT)")
            .await
            .unwrap();
        db.execute_unprepared("INSERT INTO search_documents VALUES ('invalid', '2024-01-01')")
            .await
            .unwrap();
        let settings = RustokSettings::default();
        let ctx = ServerRuntimeContext::new(db, settings.clone());
        let lag = check_search_index_lag(&ctx, &settings).await;
        assert_eq!(lag.status, ReadinessStatus::Degraded);
        assert_eq!(lag.reason.as_deref(), Some("search lag check failed"));
    }

    #[tokio::test]
    async fn sqlite_search_lag_rounds_half_second_boundaries_for_readiness() {
        use sea_orm::ConnectionTrait;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE search_documents (indexed_at TEXT, updated_at TEXT)")
            .await
            .unwrap();
        let mut settings = RustokSettings::default();
        settings.readiness.search_max_lag_seconds = 0;
        let ctx = ServerRuntimeContext::new(db, settings.clone());
        for (indexed, updated, expected) in [
            ("2024-01-01 00:00:04.000", "2024-01-01 00:00:04.499", 0),
            ("2024-01-01 00:00:04.000", "2024-01-01 00:00:04.500", 1),
            ("2024-01-01 00:00:04.000", "2024-01-01 00:00:05.499", 1),
            ("2024-01-01 00:00:04.000", "2024-01-01 00:00:05.500", 2),
            ("2024-01-01 00:00:59.900", "2024-01-01 00:01:00.400", 1),
            ("1969-12-31 23:59:59.750", "1970-01-01 00:00:00.250", 1),
            (
                "2024-01-01 01:00:00.000+01:00",
                "2024-01-01 00:00:01.000+00:00",
                1,
            ),
            (
                "2024-01-01 00:00:01.000+00:00",
                "2024-01-01 01:00:00.000+01:00",
                0,
            ),
        ] {
            ctx.db()
                .execute_unprepared("DELETE FROM search_documents")
                .await
                .unwrap();
            ctx.db()
                .execute_unprepared(&format!(
                    "INSERT INTO search_documents VALUES ('{indexed}', '{updated}')"
                ))
                .await
                .unwrap();
            let check = check_search_index_lag(&ctx, &settings).await;
            if expected == 0 {
                assert_eq!(check.status, ReadinessStatus::Ok, "{indexed} -> {updated}");
            } else {
                assert_eq!(
                    check.status,
                    ReadinessStatus::Degraded,
                    "{indexed} -> {updated}"
                );
                assert!(
                    check
                        .reason
                        .as_deref()
                        .unwrap()
                        .contains(&format!("lag {expected}s"))
                );
            }
        }
    }

    #[tokio::test]
    async fn readiness_observes_worker_exit_during_dependency_io() {
        use crate::common::settings::RuntimeHostMode;
        use crate::services::module_transition_watchdog::ModuleTransitionWatchdogHandle;

        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::Worker;
        let ctx = ServerRuntimeContext::new(DatabaseConnection::default(), settings);
        let profile = ReadinessProfile::from_settings(ctx.settings());
        let task = tokio::spawn(std::future::pending::<()>());
        let abort = task.abort_handle();
        ctx.shared_insert(ModuleTransitionWatchdogHandle {
            instance_id: 1,
            join_handle: task,
        });
        let name = "worker:module_transition_watchdog";
        let initial = check_runtime_workers(&ctx)
            .into_iter()
            .find(|check| check.name == name)
            .unwrap();
        assert_eq!(initial.status, ReadinessStatus::Ok);

        let pending = vec![PendingReadinessCheck::new(
            "dependency",
            "dependency",
            DependencyCriticality::Critical,
            async move {
                abort.abort();
                tokio::time::timeout(Duration::from_secs(1), async {
                    while !abort.is_finished() {
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .expect("worker exits before dependency observation completes");
                check(
                    "dependency",
                    DependencyCriticality::Critical,
                    ReadinessStatus::Ok,
                    None,
                )
            },
        )];
        let response = finish_readiness_checks(
            &ctx,
            profile,
            Vec::new(),
            Vec::new(),
            pending,
            &[],
            tokio::time::Instant::now() + READINESS_TIMEOUT,
        )
        .await;
        let observed = response
            .checks
            .iter()
            .find(|check| check.name == name)
            .unwrap();
        assert_eq!(observed.criticality, DependencyCriticality::Critical);
        assert_eq!(observed.status, ReadinessStatus::Unhealthy);
        assert_eq!(response.status, ReadinessStatus::Unhealthy);
        assert_eq!(
            readiness_http_status(response.status),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }

    #[tokio::test]
    async fn readiness_checks_run_concurrently() {
        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
        let pending = (0..2)
            .map(|_| {
                let barrier = barrier.clone();
                PendingReadinessCheck::new(
                    "parallel",
                    "dependency",
                    DependencyCriticality::Critical,
                    async move {
                        barrier.wait().await;
                        check(
                            "parallel",
                            DependencyCriticality::Critical,
                            ReadinessStatus::Ok,
                            None,
                        )
                    },
                )
            })
            .collect();
        let checks = run_readiness_checks(
            pending,
            tokio::time::Instant::now() + Duration::from_secs(1),
        )
        .await;
        assert_eq!(checks.len(), 2);
        assert!(
            checks
                .iter()
                .all(|check| check.status == ReadinessStatus::Ok)
        );
    }

    #[tokio::test]
    async fn readiness_deadline_preserves_completed_and_uses_unfinished_criticality() {
        for criticality in [
            DependencyCriticality::NonCritical,
            DependencyCriticality::Critical,
        ] {
            let pending = vec![
                PendingReadinessCheck::new(
                    "finished",
                    "dependency",
                    DependencyCriticality::Critical,
                    std::future::ready(check(
                        "finished",
                        DependencyCriticality::Critical,
                        ReadinessStatus::Ok,
                        None,
                    )),
                ),
                PendingReadinessCheck::new(
                    "unfinished",
                    "module",
                    criticality,
                    std::future::pending::<ReadinessCheck>(),
                ),
            ];
            let checks = run_readiness_checks(
                pending,
                tokio::time::Instant::now() + Duration::from_millis(100),
            )
            .await;
            assert_eq!(checks.len(), 2);
            assert!(
                checks.iter().any(|check| {
                    check.name == "finished" && check.status == ReadinessStatus::Ok
                })
            );
            let unfinished = checks
                .iter()
                .find(|check| check.name == "unfinished")
                .unwrap();
            assert_eq!(unfinished.kind, "module");
            assert_eq!(unfinished.criticality, criticality);
            assert_eq!(
                aggregate_status(&checks, &[]),
                status_for_failure(criticality)
            );
        }
    }

    #[tokio::test]
    async fn readiness_admits_required_checks_before_a_full_optional_queue() {
        let mut pending: Vec<_> = (0..READINESS_CONCURRENCY)
            .map(|index| {
                PendingReadinessCheck::new(
                    format!("optional:{index}"),
                    "dependency",
                    DependencyCriticality::NonCritical,
                    std::future::pending::<ReadinessCheck>(),
                )
            })
            .collect();
        pending.push(PendingReadinessCheck::new(
            "required",
            "dependency",
            DependencyCriticality::Critical,
            std::future::ready(check(
                "required",
                DependencyCriticality::Critical,
                ReadinessStatus::Ok,
                None,
            )),
        ));
        let checks = run_readiness_checks(
            pending,
            tokio::time::Instant::now() + Duration::from_millis(100),
        )
        .await;
        assert_eq!(checks.len(), READINESS_CONCURRENCY + 1);
        assert!(
            checks
                .iter()
                .any(|check| { check.name == "required" && check.status == ReadinessStatus::Ok })
        );
        assert_eq!(aggregate_status(&checks, &[]), ReadinessStatus::Degraded);
    }

    fn check(
        name: &str,
        criticality: DependencyCriticality,
        status: ReadinessStatus,
        reason: Option<&str>,
    ) -> ReadinessCheck {
        ReadinessCheck {
            name: name.to_string(),
            kind: "dependency",
            criticality,
            status,
            latency_ms: 1,
            reason: reason.map(str::to_string),
        }
    }

    #[test]
    fn aggregate_is_unhealthy_when_critical_dependency_is_unhealthy() {
        let checks = vec![check(
            "database",
            DependencyCriticality::Critical,
            ReadinessStatus::Unhealthy,
            Some("db down"),
        )];

        let status = aggregate_status(&checks, &[]);

        assert_eq!(status, ReadinessStatus::Unhealthy);
    }

    #[test]
    fn aggregate_is_degraded_when_only_non_critical_dependency_fails() {
        let checks = vec![check(
            "search",
            DependencyCriticality::NonCritical,
            ReadinessStatus::Degraded,
            Some("timeout"),
        )];

        let status = aggregate_status(&checks, &[]);

        assert_eq!(status, ReadinessStatus::Degraded);
    }

    #[test]
    fn aggregate_is_degraded_when_non_critical_module_is_degraded() {
        let modules = vec![ReadinessCheck {
            name: "module:blog".to_string(),
            kind: "module",
            criticality: DependencyCriticality::NonCritical,
            status: ReadinessStatus::Degraded,
            latency_ms: 1,
            reason: Some("module reported degraded".to_string()),
        }];

        let status = aggregate_status(&[], &modules);

        assert_eq!(status, ReadinessStatus::Degraded);
    }

    #[tokio::test]
    async fn dependency_circuit_failures_do_not_cross_runtime_contexts() {
        let first = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let second = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let first_circuits = first.shared_get_or_insert_with(ReadinessCircuitRegistry::default);
        let second_circuits = second.shared_get_or_insert_with(ReadinessCircuitRegistry::default);
        let cloned_circuits = first
            .clone()
            .shared_get_or_insert_with(ReadinessCircuitRegistry::default);
        let name = "same_dependency_name_in_separate_hosts";

        for _ in 0..CIRCUIT_BREAKER_FAILURE_THRESHOLD {
            let failed = run_guarded_check(
                &first_circuits,
                name,
                DependencyCriticality::Critical,
                "dependency",
                || async { Err("first runtime's dependency failed".to_string()) },
            )
            .await;
            assert_eq!(failed.status, ReadinessStatus::Unhealthy);
        }

        let first_probe = run_guarded_check(
            &cloned_circuits,
            name,
            DependencyCriticality::Critical,
            "dependency",
            || async { Ok(()) },
        )
        .await;
        assert_eq!(first_probe.status, ReadinessStatus::Unhealthy);
        assert!(
            first_probe
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("circuit open"))
        );

        let second_probe = run_guarded_check(
            &second_circuits,
            name,
            DependencyCriticality::Critical,
            "dependency",
            || async { Ok(()) },
        )
        .await;
        assert_eq!(second_probe.status, ReadinessStatus::Ok);
    }

    #[tokio::test]
    async fn overlapping_dependency_checks_share_one_failure_without_blocking_other_names() {
        let circuits = ReadinessCircuitRegistry::default();
        let (finish, pending) = tokio::sync::oneshot::channel::<()>();
        let mut first = Box::pin(run_guarded_check(
            &circuits,
            "shared",
            DependencyCriticality::Critical,
            "dependency",
            || async {
                pending.await.unwrap();
                Err("dependency failed".to_string())
            },
        ));
        assert!(futures_util::poll!(&mut first).is_pending());

        let mut second = Box::pin(run_guarded_check(
            &circuits,
            "shared",
            DependencyCriticality::Critical,
            "dependency",
            || async { panic!("overlapping check must reuse the observation") },
        ));
        assert!(futures_util::poll!(&mut second).is_pending());

        let independent = run_guarded_check(
            &circuits,
            "independent",
            DependencyCriticality::Critical,
            "dependency",
            || async { Ok(()) },
        )
        .await;
        assert_eq!(independent.status, ReadinessStatus::Ok);

        finish.send(()).unwrap();
        let first = first.await;
        let second = second.await;
        assert_eq!(first.status, ReadinessStatus::Unhealthy);
        assert_eq!(second.status, first.status);
        assert_eq!(second.reason, first.reason);
        assert_eq!(
            circuits
                .circuit("shared")
                .state
                .lock()
                .await
                .consecutive_failures,
            1
        );
    }

    #[tokio::test]
    async fn overlapping_probe_does_not_reuse_stale_result_after_leader_cancellation() {
        let circuits = ReadinessCircuitRegistry::default();
        let name = "cancelled_leader";
        let circuit = circuits.circuit(name);

        let previous = run_guarded_check(
            &circuits,
            name,
            DependencyCriticality::Critical,
            "dependency",
            || async { Err("previous failure".to_string()) },
        )
        .await;
        assert_eq!(previous.status, ReadinessStatus::Unhealthy);

        let mut leader = Box::pin(run_guarded_check(
            &circuits,
            name,
            DependencyCriticality::Critical,
            "dependency",
            std::future::pending::<std::result::Result<(), String>>,
        ));
        assert!(futures_util::poll!(&mut leader).is_pending());
        let mut waiter = Box::pin(run_guarded_check(
            &circuits,
            name,
            DependencyCriticality::Critical,
            "dependency",
            || async { Ok(()) },
        ));
        assert!(futures_util::poll!(&mut waiter).is_pending());
        let before_cancel = circuit.observation_sequence();
        drop(leader);
        assert_eq!(circuit.observation_sequence(), before_cancel);

        let recovered = waiter.await;
        assert_eq!(recovered.status, ReadinessStatus::Ok);
        assert_eq!(circuit.observation_sequence(), before_cancel + 1);
        assert_eq!(circuit.state.lock().await.consecutive_failures, 0);
    }

    #[tokio::test]
    async fn failed_half_open_check_reopens_and_cancelled_probe_keeps_recovery_available() {
        let circuits = ReadinessCircuitRegistry::default();
        let circuit = circuits.circuit("recovering");
        {
            let mut state = circuit.state.lock().await;
            for _ in 0..CIRCUIT_BREAKER_FAILURE_THRESHOLD {
                circuit.record_observation(
                    &mut state,
                    "recovering",
                    Err("dependency failed".to_string()),
                );
            }
            state.open_until = Some(Instant::now());
        }

        let mut cancelled = Box::pin(run_guarded_check(
            &circuits,
            "recovering",
            DependencyCriticality::Critical,
            "dependency",
            std::future::pending::<std::result::Result<(), String>>,
        ));
        assert!(futures_util::poll!(&mut cancelled).is_pending());
        assert!(circuit.state.try_lock().is_err());
        drop(cancelled);
        assert_eq!(
            circuit.state.lock().await.consecutive_failures,
            CIRCUIT_BREAKER_FAILURE_THRESHOLD
        );

        let failed = run_guarded_check(
            &circuits,
            "recovering",
            DependencyCriticality::Critical,
            "dependency",
            || async { Err("recovery failed".to_string()) },
        )
        .await;
        assert_eq!(failed.status, ReadinessStatus::Unhealthy);
        assert!(
            circuit
                .state
                .lock()
                .await
                .open_for(Instant::now())
                .is_some()
        );

        let skipped = run_guarded_check(
            &circuits,
            "recovering",
            DependencyCriticality::Critical,
            "dependency",
            || async { panic!("open circuit must not perform I/O") },
        )
        .await;
        assert_eq!(skipped.status, ReadinessStatus::Unhealthy);
        assert!(skipped.reason.unwrap().starts_with("circuit open"));

        circuit.state.lock().await.open_until = Some(Instant::now());
        let recovered = run_guarded_check(
            &circuits,
            "recovering",
            DependencyCriticality::Critical,
            "dependency",
            || async { Ok(()) },
        )
        .await;
        assert_eq!(recovered.status, ReadinessStatus::Ok);
        let state = circuit.state.lock().await;
        assert_eq!(state.consecutive_failures, 0);
        assert!(state.open_until.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn guarded_check_times_out_and_degrades_non_critical_dependency() {
        let circuits = ReadinessCircuitRegistry::default();
        let result = PendingReadinessCheck::guarded(
            &circuits,
            "slow_non_critical",
            "dependency",
            DependencyCriticality::NonCritical,
            std::future::pending,
        )
        .future
        .await;

        assert_eq!(result.status, ReadinessStatus::Degraded);
        assert!(
            result
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("timed out"))
        );
    }

    #[test]
    fn reasons_collect_context_for_degradation() {
        let checks = vec![check(
            "search",
            DependencyCriticality::NonCritical,
            ReadinessStatus::Degraded,
            Some("connect error"),
        )];

        let reasons = collect_reasons(&checks, &[]);

        assert_eq!(reasons.len(), 1);
        assert!(reasons[0].contains("search"));
        assert!(reasons[0].contains("connect error"));
    }

    #[test]
    fn parse_host_port_supports_scheme_and_explicit_port() {
        let (host, port) = parse_host_port("http://localhost:7700/search").expect("valid url");
        assert_eq!(host, "localhost");
        assert_eq!(port, 7700);
    }

    #[test]
    fn parse_host_port_uses_https_default_port() {
        let (host, port) =
            parse_host_port("https://search.example.test/search").expect("valid url");
        assert_eq!(host, "search.example.test");
        assert_eq!(port, 443);
    }

    #[test]
    fn parse_host_port_strips_userinfo_and_supports_bracketed_ipv6() {
        let (host, port) =
            parse_host_port("https://user:secret@[2001:db8::1]:9443/search").expect("valid url");
        assert_eq!(host, "2001:db8::1");
        assert_eq!(port, 9443);
    }

    #[test]
    fn parse_host_port_ignores_queries_fragments_and_uses_url_authority() {
        assert_eq!(
            parse_host_port("https://search.example.test?access_token=private#fragment"),
            Ok(("search.example.test".to_string(), 443))
        );
        assert_eq!(
            parse_host_port("localhost:7700/search?debug=1"),
            Ok(("localhost".to_string(), 7700))
        );
    }

    #[test]
    fn parse_host_port_rejects_malformed_authorities_and_ports() {
        for invalid in [
            "",
            "http://",
            "ftp://search.example.test",
            "http://search.example.test:0",
            "http://search.example.test:99999",
            "http://2001:db8::1",
        ] {
            assert!(
                parse_host_port(invalid).is_err(),
                "accepted invalid URL: {invalid}"
            );
        }
    }

    #[test]
    fn tenant_invalidation_listener_status_codes_are_stable() {
        let healthy = TenantInvalidationListenerSnapshot {
            status: TenantInvalidationListenerStatus::Healthy,
            last_error: None,
            redis_required: false,
            local_ready: true,
            subscriber_ready: true,
            reconciliation_healthy: true,
        };
        let degraded = TenantInvalidationListenerSnapshot {
            status: TenantInvalidationListenerStatus::Degraded,
            last_error: Some("redis unavailable".to_string()),
            redis_required: true,
            local_ready: true,
            subscriber_ready: false,
            reconciliation_healthy: false,
        };

        assert_eq!(healthy.status.metric_value(), 2);
        assert_eq!(degraded.status.metric_value(), 3);
    }

    #[test]
    fn readiness_profile_only_requires_local_workers_in_full_and_worker_modes() {
        for (host_mode, expected) in [
            (crate::common::settings::RuntimeHostMode::Full, true),
            (crate::common::settings::RuntimeHostMode::Worker, true),
            (crate::common::settings::RuntimeHostMode::Api, false),
            (crate::common::settings::RuntimeHostMode::AdminSsr, false),
            (
                crate::common::settings::RuntimeHostMode::StorefrontSsr,
                false,
            ),
            (
                crate::common::settings::RuntimeHostMode::RegistryOnly,
                false,
            ),
        ] {
            let mut settings = RustokSettings::default();
            settings.runtime.host_mode = host_mode;
            let profile = ReadinessProfile::from_settings(&settings);
            assert_eq!(profile.includes_local_worker_checks(), expected);
        }
    }

    #[test]
    fn surface_host_mode_worker_check_is_non_critical() {
        let check = worker_host_mode_check();
        assert_eq!(check.status, ReadinessStatus::Ok);
        assert_eq!(check.criticality, DependencyCriticality::NonCritical);
        assert_eq!(aggregate_status(&[check], &[]), ReadinessStatus::Ok);
    }

    #[test]
    fn readiness_profile_skips_runtime_dependencies_for_registry_only_mode() {
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = crate::common::settings::RuntimeHostMode::RegistryOnly;

        let profile = ReadinessProfile::from_settings(&settings);

        assert!(!profile.includes_runtime_dependencies());
        assert!(!profile.includes_module_health());
    }

    #[tokio::test]
    async fn serving_schema_probe_delegates_selected_events_backend() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        for table in [
            "tenants",
            "users",
            "iggy_journal_checkpoint",
            "iggy_event_publications",
        ] {
            db.execute_unprepared(&format!("CREATE TABLE {table} (id INTEGER PRIMARY KEY)"))
                .await
                .unwrap();
        }
        let mut settings = RustokSettings::default();
        settings.events.delivery_profile = EventDeliveryProfile::Iggy;
        settings.features.search_indexing = false;
        let ctx = ServerRuntimeContext::new(db.clone(), settings);
        assert_eq!(
            check_required_database_schema(&ctx, ctx.settings())
                .await
                .unwrap_err(),
            "required table `iggy_module_completions` is unavailable"
        );
        db.execute_unprepared("CREATE TABLE iggy_module_completions (id INTEGER PRIMARY KEY)")
            .await
            .unwrap();
        check_required_database_schema(&ctx, ctx.settings())
            .await
            .unwrap();
    }

    #[test]
    fn required_database_schema_tables_follow_runtime_features() {
        let mut settings = RustokSettings::default();
        settings.features.search_indexing = false;

        assert_eq!(
            required_database_schema_tables(&settings, EventDeliveryProfile::Outbox),
            vec!["tenants", "users", "sys_events"]
        );

        settings.features.search_indexing = true;
        assert_eq!(
            required_database_schema_tables(&settings, EventDeliveryProfile::OutboxIggy),
            vec!["tenants", "users", "sys_events", "search_documents"]
        );

        assert_eq!(
            required_database_schema_tables(&settings, EventDeliveryProfile::Iggy),
            vec![
                "tenants",
                "users",
                "iggy_journal_checkpoint",
                "iggy_event_publications",
                "iggy_module_completions",
                "search_documents",
            ]
        );
    }

    #[test]
    fn registry_iggy_schema_does_not_require_outbox_or_consumer_tables() {
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = crate::common::settings::RuntimeHostMode::RegistryOnly;
        settings.features.search_indexing = true;
        assert_eq!(
            required_database_schema_tables(&settings, EventDeliveryProfile::Iggy),
            vec![
                "tenants",
                "users",
                "iggy_journal_checkpoint",
                "iggy_event_publications"
            ]
        );
    }

    #[tokio::test]
    async fn registry_schema_readiness_requires_active_composition_on_other_http_hosts() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        for table in REGISTRY_CATALOG_SCHEMA_TABLES {
            db.execute_unprepared(&format!("CREATE TABLE {table} (id INTEGER PRIMARY KEY)"))
                .await
                .unwrap();
        }
        assert!(check_registry_catalog_schema(&db, true).await.is_ok());
        assert_eq!(
            check_registry_catalog_schema(&db, false).await.unwrap_err(),
            "required catalog table `platform_state` is unavailable"
        );
        db.execute_unprepared("CREATE TABLE platform_state (id INTEGER PRIMARY KEY)")
            .await
            .unwrap();
        assert!(check_registry_catalog_schema(&db, false).await.is_ok());
    }

    #[tokio::test]
    async fn registry_schema_readiness_static_inventory_needs_no_marketplace_schema() {
        crate::services::static_module_registry::assert_static_registry_does_not_depend_on_marketplace()
            .await;
    }

    #[tokio::test]
    async fn registry_schema_readiness_ignores_search_but_requires_the_admitted_writer_table() {
        use crate::common::settings::RuntimeHostMode;
        use rustok_core::events::EventTransport;
        use rustok_outbox::OutboxTransport;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        for table in ["tenants", "users", "sys_events"]
            .into_iter()
            .chain(REGISTRY_CATALOG_SCHEMA_TABLES.iter().copied())
        {
            db.execute_unprepared(&format!("CREATE TABLE {table} (id INTEGER PRIMARY KEY)"))
                .await
                .unwrap();
        }

        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::RegistryOnly;
        settings.features.search_indexing = true;
        settings.events.delivery_profile = EventDeliveryProfile::Outbox;
        let registry_ctx = ServerRuntimeContext::new(db.clone(), settings.clone());
        registry_ctx
            .shared_insert(Arc::new(OutboxTransport::new(db.clone())) as Arc<dyn EventTransport>);

        let readiness = collect_readiness(registry_ctx.clone(), ModuleRegistry::new()).await;
        assert_eq!(readiness_http_status(readiness.status), StatusCode::OK);
        let schema = readiness
            .checks
            .iter()
            .find(|check| check.name == "database_schema")
            .unwrap();
        assert_eq!(schema.status, ReadinessStatus::Ok);
        assert!(
            readiness
                .checks
                .iter()
                .all(|check| check.name != "search_index_lag")
        );

        let catalog = readiness
            .checks
            .iter()
            .find(|check| check.name == "registry_catalog_schema")
            .unwrap();
        assert_eq!(catalog.status, ReadinessStatus::Ok);
        assert_eq!(catalog.criticality, DependencyCriticality::Critical);

        // Failure of the registry's only application surface must be visible
        // even while its database and event-writer checks are healthy.
        db.execute_unprepared("DROP TABLE registry_module_release_artifacts")
            .await
            .unwrap();
        let readiness = collect_readiness(registry_ctx.clone(), ModuleRegistry::new()).await;
        let catalog = readiness
            .checks
            .iter()
            .find(|check| check.name == "registry_catalog_schema")
            .unwrap();
        assert_eq!(catalog.status, ReadinessStatus::Unhealthy);
        assert_eq!(
            readiness_http_status(readiness.status),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            catalog.reason.as_deref(),
            Some("required catalog table `registry_module_release_artifacts` is unavailable")
        );
        db.execute_unprepared(
            "CREATE TABLE registry_module_release_artifacts (id INTEGER PRIMARY KEY)",
        )
        .await
        .unwrap();

        settings.runtime.host_mode = RuntimeHostMode::Api;
        let api_ctx = ServerRuntimeContext::new(db.clone(), settings);
        assert_eq!(
            check_required_database_schema(&api_ctx, api_ctx.settings())
                .await
                .unwrap_err(),
            "required table `search_documents` is unavailable",
        );

        db.execute_unprepared("DROP TABLE sys_events")
            .await
            .unwrap();
        let readiness = collect_readiness(registry_ctx, ModuleRegistry::new()).await;
        let schema = readiness
            .checks
            .iter()
            .find(|check| check.name == "database_schema")
            .unwrap();
        assert_eq!(
            schema.reason.as_deref(),
            Some("required table `sys_events` is unavailable")
        );
        assert_eq!(
            readiness_http_status(readiness.status),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }

    #[tokio::test]
    async fn dispatcher_readiness_tracks_registration_and_task_liveness() {
        use crate::services::module_event_dispatcher::{
            ModuleEventDispatcherHandle, ModuleEventDispatcherRequirement,
        };
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());
        let check = || {
            check_runtime_workers(&ctx)
                .into_iter()
                .find(|check| check.name == "worker:module_event_dispatcher")
                .unwrap()
        };
        // An uninitialized listener set must not be mistaken for no listeners.
        assert_eq!(check().status, ReadinessStatus::Unhealthy);
        ctx.shared_insert(ModuleEventDispatcherRequirement(false));
        assert_eq!(check().status, ReadinessStatus::Ok);
        assert_eq!(check().criticality, DependencyCriticality::NonCritical);
        ctx.shared_insert(ModuleEventDispatcherRequirement(true));
        assert_eq!(check().status, ReadinessStatus::Unhealthy);

        ctx.shared_insert(ModuleEventDispatcherHandle::for_test());
        assert_eq!(check().status, ReadinessStatus::Ok);
        assert!(
            ctx.shared_map::<ModuleEventDispatcherHandle, _>(ModuleEventDispatcherHandle::abort)
                .is_some()
        );
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while ctx.shared_map::<ModuleEventDispatcherHandle, _>(
                ModuleEventDispatcherHandle::is_finished,
            ) != Some(true)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(check().status, ReadinessStatus::Unhealthy);
    }

    #[tokio::test]
    async fn module_work_scheduler_readiness_tracks_registration_and_liveness() {
        use crate::services::app_lifecycle::{
            ModuleWorkSchedulerHandle, ModuleWorkSchedulerRequirement, StopHandle,
        };
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());
        let check = || {
            check_runtime_workers(&ctx)
                .into_iter()
                .find(|check| check.name == "worker:module_work_scheduler")
                .unwrap()
        };
        // Unknown registration state is not equivalent to an empty set.
        assert_eq!(check().status, ReadinessStatus::Unhealthy);
        ctx.shared_insert(ModuleWorkSchedulerRequirement(false));
        assert_eq!(check().status, ReadinessStatus::Ok);
        assert_eq!(check().criticality, DependencyCriticality::NonCritical);
        ctx.shared_insert(ModuleWorkSchedulerRequirement(true));
        assert_eq!(check().status, ReadinessStatus::Unhealthy);

        let task = tokio::spawn(std::future::pending::<()>());
        let abort = task.abort_handle();
        ctx.shared_insert(ModuleWorkSchedulerHandle::new(task));
        assert_eq!(check().status, ReadinessStatus::Ok);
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
        assert_eq!(check().status, ReadinessStatus::Unhealthy);

        // Shutdown must fail readiness even before the task has exited.
        let task = tokio::spawn(std::future::pending::<()>());
        let abort = task.abort_handle();
        ctx.shared_insert(ModuleWorkSchedulerHandle::new(task));
        assert_eq!(check().status, ReadinessStatus::Ok);
        let stop = StopHandle::ensure(&ctx);
        stop.stop().await;
        assert_eq!(check().status, ReadinessStatus::Unhealthy);
        abort.abort();
    }

    #[cfg(feature = "mod-payment")]
    #[tokio::test]
    async fn payment_recovery_readiness_tracks_a_real_worker() {
        use crate::services::payment_provider_event_worker::{
            PaymentProviderEventWorkerHandle, spawn_payment_provider_event_worker,
        };
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());
        let check = || {
            check_runtime_workers(&ctx)
                .into_iter()
                .find(|check| check.name == "worker:payment_provider_event_recovery")
                .unwrap()
        };
        assert_eq!(check().status, ReadinessStatus::Unhealthy);
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        ctx.shared_insert(spawn_payment_provider_event_worker(ctx.clone(), stop_rx));
        assert_eq!(check().status, ReadinessStatus::Ok);
        stop_tx.send(true).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while ctx.shared_map::<PaymentProviderEventWorkerHandle, _>(
                PaymentProviderEventWorkerHandle::is_finished,
            ) != Some(true)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(check().status, ReadinessStatus::Unhealthy);
    }

    #[test]
    fn required_runtime_worker_missing_is_unhealthy() {
        let check = runtime_worker_check("worker:outbox_relay", true, None, false);

        assert_eq!(check.kind, "worker");
        assert_eq!(check.criticality, DependencyCriticality::Critical);
        assert_eq!(check.status, ReadinessStatus::Unhealthy);
        assert!(
            check
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("missing"))
        );
    }

    #[test]
    fn required_runtime_worker_finished_is_unhealthy() {
        let check = runtime_worker_check("worker:outbox_relay", true, Some(true), false);

        assert_eq!(check.criticality, DependencyCriticality::Critical);
        assert_eq!(check.status, ReadinessStatus::Unhealthy);
        assert!(
            check
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("failed"))
        );
    }

    #[test]
    fn required_runtime_worker_running_is_ready() {
        let check = runtime_worker_check("worker:outbox_relay", true, Some(false), false);

        assert_eq!(check.criticality, DependencyCriticality::Critical);
        assert_eq!(check.status, ReadinessStatus::Ok);
        assert!(check.reason.is_none());
    }

    #[test]
    fn required_runtime_worker_stopping_is_unhealthy() {
        let check = runtime_worker_check("worker:outbox_relay", true, Some(false), true);

        assert_eq!(check.criticality, DependencyCriticality::Critical);
        assert_eq!(check.status, ReadinessStatus::Unhealthy);
        assert!(
            check
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("stopping"))
        );
    }

    #[test]
    fn delegated_outbox_requires_its_own_live_queue_evidence() {
        let settings = RustokSettings::default();
        let module_status = |slug, checks: &[ReadinessCheck]| {
            project_host_backed_module(slug, &settings, Some(EventDeliveryProfile::Outbox), checks)
                .status
        };
        let evidence = |name: &str, status| ReadinessCheck {
            name: name.into(),
            kind: "dependency",
            criticality: DependencyCriticality::NonCritical,
            status,
            latency_ms: 0,
            reason: None,
        };
        let mut checks = vec![evidence("event_transport", ReadinessStatus::Ok)];
        assert_eq!(module_status("events", &checks), ReadinessStatus::Ok);
        assert_eq!(module_status("outbox", &checks), ReadinessStatus::Degraded);
        checks.push(evidence("outbox_pending_lag", ReadinessStatus::Degraded));
        assert_eq!(module_status("outbox", &checks), ReadinessStatus::Degraded);
        checks[1].status = ReadinessStatus::Ok;
        assert_eq!(module_status("outbox", &checks), ReadinessStatus::Ok);
        checks.push(evidence("email_backend", ReadinessStatus::Degraded));
        assert_eq!(module_status("email", &checks), ReadinessStatus::Degraded);
    }

    #[test]
    fn delegated_outbox_is_inactive_only_on_live_standalone_iggy() {
        let mut settings = RustokSettings::default();
        settings.events.delivery_profile = EventDeliveryProfile::Iggy;
        let transport = check(
            "event_transport",
            DependencyCriticality::Critical,
            ReadinessStatus::Ok,
            None,
        );
        let checks = [transport];

        for profile in [
            None,
            Some(EventDeliveryProfile::Outbox),
            Some(EventDeliveryProfile::OutboxIggy),
        ] {
            let outbox = project_host_backed_module("outbox", &settings, profile, &checks);
            assert_eq!(outbox.status, ReadinessStatus::Degraded);
            assert_eq!(
                outbox.reason.as_deref(),
                Some("host readiness check outbox_pending_lag is missing"),
            );
        }

        let outbox = project_host_backed_module(
            "outbox",
            &settings,
            Some(EventDeliveryProfile::Iggy),
            &checks,
        );
        assert_eq!(outbox.status, ReadinessStatus::Ok);
        assert_eq!(aggregate_status(&checks, &[outbox]), ReadinessStatus::Ok);
    }

    #[test]
    fn email_backend_is_degraded_when_disabled() {
        let mut settings = RustokSettings::default();
        settings.email.provider = EmailProvider::None;

        let check = email_backend_disabled_check(&settings).expect("disabled provider");

        assert_eq!(check.name, "email_backend");
        assert_eq!(check.criticality, DependencyCriticality::NonCritical);
        assert_eq!(check.status, ReadinessStatus::Degraded);
        assert!(
            check
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("disabled"))
        );
    }

    #[test]
    fn enabled_smtp_requires_a_real_readiness_probe() {
        let mut settings = RustokSettings::default();
        settings.email.provider = EmailProvider::Smtp;
        settings.email.enabled = true;

        assert!(email_backend_disabled_check(&settings).is_none());
    }

    #[test]
    fn email_backend_is_degraded_when_smtp_is_disabled() {
        let mut settings = RustokSettings::default();
        settings.email.provider = EmailProvider::Smtp;
        settings.email.enabled = false;

        let check = email_backend_disabled_check(&settings).expect("disabled provider");

        assert_eq!(check.status, ReadinessStatus::Degraded);
        assert!(
            check
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("disabled"))
        );
    }

    #[test]
    fn readiness_http_status_maps_unhealthy_to_service_unavailable() {
        assert_eq!(
            super::readiness_http_status(ReadinessStatus::Ok),
            StatusCode::OK
        );
        assert_eq!(
            super::readiness_http_status(ReadinessStatus::Degraded),
            StatusCode::OK
        );
        assert_eq!(
            super::readiness_http_status(ReadinessStatus::Unhealthy),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }

    #[test]
    fn cache_readiness_reason_does_not_echo_backend_diagnostics() {
        assert_eq!(
            super::cache_recovery_readiness_reason(3),
            "cache recovery is incomplete (3 generations pending)"
        );
    }

    struct DiagnosticModule {
        slug: &'static str,
        status: Option<HealthStatus>,
        calls: Arc<AtomicU64>,
    }

    impl rustok_core::MigrationSource for DiagnosticModule {
        fn migrations(&self) -> Vec<Box<dyn rustok_core::MigrationTrait>> {
            Vec::new()
        }
    }

    #[async_trait::async_trait]
    impl rustok_core::RusToKModule for DiagnosticModule {
        fn slug(&self) -> &'static str {
            self.slug
        }

        fn name(&self) -> &'static str {
            self.slug
        }

        fn description(&self) -> &'static str {
            "Module health diagnostic fixture"
        }

        fn version(&self) -> &'static str {
            "1.0.0"
        }

        async fn health(&self) -> HealthStatus {
            self.calls.fetch_add(1, Ordering::Relaxed);
            match self.status {
                Some(status) => status,
                None => std::future::pending().await,
            }
        }
    }

    #[tokio::test]
    async fn stalled_module_does_not_hide_other_diagnostics() {
        let fast_calls = Arc::new(AtomicU64::new(0));
        let registry = ModuleRegistry::new()
            .register(DiagnosticModule {
                slug: "stalled",
                status: None,
                calls: Arc::new(AtomicU64::new(0)),
            })
            .register(DiagnosticModule {
                slug: "fast",
                status: Some(HealthStatus::Unhealthy),
                calls: Arc::clone(&fast_calls),
            });
        let deadline = tokio::time::Instant::now() + Duration::from_millis(250);
        let collection = collect_module_health(&registry, deadline);
        tokio::pin!(collection);

        // The slow probe is still pending, but the fast probe has already run.
        assert!(futures_util::poll!(&mut collection).is_pending());
        assert_eq!(fast_calls.load(Ordering::Relaxed), 1);

        let result = tokio::time::timeout(Duration::from_secs(2), collection)
            .await
            .expect("stalled probe is bounded");
        assert_eq!(result.status, "unhealthy");
        let statuses: Vec<_> = result
            .modules
            .iter()
            .map(|module| (module.slug.as_str(), module.status.as_str()))
            .collect();
        assert_eq!(statuses, [("fast", "unhealthy"), ("stalled", "degraded")]);
    }

    #[tokio::test]
    async fn expired_module_diagnostic_budget_skips_health_io() {
        let calls = Arc::new(AtomicU64::new(0));
        let registry = ModuleRegistry::new().register(DiagnosticModule {
            slug: "queued",
            status: Some(HealthStatus::Healthy),
            calls: Arc::clone(&calls),
        });

        let result = collect_module_health(&registry, tokio::time::Instant::now()).await;
        assert_eq!(calls.load(Ordering::Relaxed), 0);
        assert_eq!(result.status, "degraded");
        assert_eq!(result.modules.len(), 1);
        assert_eq!(result.modules[0].status, "degraded");
    }

    #[test]
    fn resolve_modules_health_status_distinguishes_tri_state() {
        assert_eq!(super::resolve_modules_health_status(false, false), "ok");
        assert_eq!(
            super::resolve_modules_health_status(false, true),
            "degraded"
        );
        assert_eq!(
            super::resolve_modules_health_status(true, false),
            "unhealthy"
        );
        assert_eq!(
            super::resolve_modules_health_status(true, true),
            "unhealthy"
        );
    }

    #[test]
    fn anonymous_readiness_response_exposes_only_the_aggregate_status() {
        let response = ReadinessResponse {
            status: ReadinessStatus::Degraded,
            checks: vec![ReadinessCheck {
                name: "database_schema".to_string(),
                kind: "dependency",
                criticality: DependencyCriticality::Critical,
                status: ReadinessStatus::Unhealthy,
                latency_ms: 12,
                reason: Some("private schema detail".to_string()),
            }],
            modules: vec![ReadinessCheck {
                name: "private-module".to_string(),
                kind: "module",
                criticality: DependencyCriticality::NonCritical,
                status: ReadinessStatus::Unhealthy,
                latency_ms: 0,
                reason: Some("private detail".to_string()),
            }],
            degraded_reasons: vec!["private schema detail".to_string()],
        };

        let response = redact_readiness_details(response, false);

        assert_eq!(response.status, ReadinessStatus::Degraded);
        assert!(response.checks.is_empty());
        assert!(response.modules.is_empty());
        assert!(response.degraded_reasons.is_empty());
    }

    #[tokio::test]
    async fn readiness_details_require_host_read_authority() {
        let anonymous = crate::host_authority::with_host_authority_scope(None, async {
            readiness_details_authorized()
        })
        .await;
        assert!(!anonymous);

        let read_authority =
            HostAuthorityContext::read(uuid::Uuid::new_v4()).expect("non-nil operator actor");
        let can_read =
            crate::host_authority::with_host_authority_scope(Some(read_authority), async {
                readiness_details_authorized()
            })
            .await;
        assert!(can_read);

        let manage_authority =
            HostAuthorityContext::manage(uuid::Uuid::new_v4()).expect("non-nil operator actor");
        let can_manage =
            crate::host_authority::with_host_authority_scope(Some(manage_authority), async {
                readiness_details_authorized()
            })
            .await;
        assert!(can_manage);
    }
}
