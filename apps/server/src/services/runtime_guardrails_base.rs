use rustok_core::events::BackpressureState;
use serde::Serialize;
use utoipa::ToSchema;

use crate::common::settings::{GuardrailRolloutMode, RuntimeHostMode, RustokSettings};
use crate::middleware::rate_limit::RateLimitNamespace;
use crate::services::event_bus::SharedEventBus;
use crate::services::event_transport_factory::EventRuntime;
use crate::services::registry_governance::RegistryGovernanceService;
use crate::services::server_runtime_context::ServerRuntimeContext;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeGuardrailStatus {
    Ok,
    Degraded,
    Critical,
}

impl RuntimeGuardrailStatus {
    pub fn metric_value(self) -> i64 {
        match self {
            Self::Ok => 0,
            Self::Degraded => 1,
            Self::Critical => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeGuardrailRollout {
    Observe,
    Enforce,
}

impl RuntimeGuardrailRollout {
    pub fn metric_value(self) -> i64 {
        match self {
            Self::Observe => 0,
            Self::Enforce => 1,
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RuntimeGuardrailSnapshot {
    pub status: RuntimeGuardrailStatus,
    pub observed_status: RuntimeGuardrailStatus,
    pub rollout: RuntimeGuardrailRollout,
    pub host_mode: String,
    pub runtime_dependencies_enabled: bool,
    pub reasons: Vec<String>,
    pub rate_limits: Vec<RateLimitGuardrailSnapshot>,
    pub event_bus: EventBusGuardrailSnapshot,
    pub event_transport: EventTransportGuardrailSnapshot,
    pub remote_executor: RemoteExecutorGuardrailSnapshot,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RateLimitGuardrailSnapshot {
    pub namespace: &'static str,
    pub backend: &'static str,
    pub distributed: bool,
    pub policy: RateLimitPolicySnapshot,
    pub active_clients: usize,
    pub total_entries: usize,
    pub healthy: bool,
    pub state: RuntimeGuardrailStatus,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RateLimitPolicySnapshot {
    pub enabled: bool,
    pub max_requests: usize,
    pub window_seconds: u64,
    pub trusted_auth_dimensions: bool,
    pub memory_warning_entries: usize,
    pub memory_critical_entries: usize,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct EventBusGuardrailSnapshot {
    pub backpressure_enabled: bool,
    pub current_depth: usize,
    pub max_depth: usize,
    pub state: RuntimeGuardrailStatus,
    pub events_rejected: u64,
    pub warning_count: u64,
    pub critical_count: u64,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct EventTransportGuardrailSnapshot {
    pub relay_fallback_active: bool,
    pub channel_capacity: usize,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RemoteExecutorGuardrailSnapshot {
    pub enabled: bool,
    pub token_configured: bool,
    pub lease_ttl_ms: u64,
    pub requeue_scan_interval_ms: u64,
    pub active_claims: u64,
    pub expired_claims: u64,
    pub state: RuntimeGuardrailStatus,
}

pub async fn collect_runtime_guardrail_snapshot(
    ctx: &ServerRuntimeContext,
) -> RuntimeGuardrailSnapshot {
    let settings = ctx.settings();
    let policy = runtime_guardrail_policy_from_settings(settings);
    let mut reasons = Vec::new();
    let mut observed_status = RuntimeGuardrailStatus::Ok;

    // Probe each of the same namespaces used by readiness and metrics.
    // Start independent observations together and retain stable report order.
    let rate_limit_checks =
        futures_util::future::join_all(RateLimitNamespace::ALL.into_iter().map(|namespace| {
            let limiter = namespace.resolve(ctx);
            let policy = &policy;
            async move {
                let snapshot = match limiter {
                    Some(limiter) => {
                        Some(collect_rate_limit_snapshot(namespace, &limiter, policy).await)
                    }
                    None => None,
                };
                (namespace, snapshot)
            }
        }))
        .await;
    let mut rate_limits = Vec::with_capacity(rate_limit_checks.len());
    let rate_limits_required = settings.rate_limit.enabled && !settings.runtime.is_registry_only();
    for (namespace, snapshot) in rate_limit_checks {
        let name = namespace.as_str();
        let Some(snapshot) = snapshot else {
            if rate_limits_required {
                escalate(
                    &mut observed_status,
                    RuntimeGuardrailStatus::Critical,
                    &mut reasons,
                    format!("{name} rate limiter is not initialized"),
                );
            }
            continue;
        };
        if !snapshot.healthy {
            escalate(
                &mut observed_status,
                RuntimeGuardrailStatus::Critical,
                &mut reasons,
                format!(
                    "{name} rate-limit backend `{}` is unavailable",
                    snapshot.backend
                ),
            );
        }
        let level = match snapshot.state {
            RuntimeGuardrailStatus::Degraded => Some("warning"),
            RuntimeGuardrailStatus::Critical => Some("critical"),
            RuntimeGuardrailStatus::Ok => None,
        };
        if let Some(level) = level {
            escalate(
                &mut observed_status,
                snapshot.state,
                &mut reasons,
                format!(
                    "{name} rate-limit memory saturation {level}: {} entries",
                    snapshot.total_entries
                ),
            );
        }
        rate_limits.push(snapshot);
    }

    let event_transport = ctx
        .shared_get::<std::sync::Arc<EventRuntime>>()
        .map(|runtime| EventTransportGuardrailSnapshot {
            relay_fallback_active: runtime.relay_fallback_active,
            channel_capacity: runtime.channel_capacity,
        })
        .unwrap_or(EventTransportGuardrailSnapshot {
            relay_fallback_active: false,
            channel_capacity: 0,
        });

    let remote_executor = collect_remote_executor_snapshot(ctx, settings).await;
    if remote_executor.state == RuntimeGuardrailStatus::Degraded {
        escalate(
            &mut observed_status,
            RuntimeGuardrailStatus::Degraded,
            &mut reasons,
            format!(
                "remote executor has {} expired validation stage claims awaiting requeue",
                remote_executor.expired_claims
            ),
        );
    } else if remote_executor.state == RuntimeGuardrailStatus::Critical {
        escalate(
            &mut observed_status,
            RuntimeGuardrailStatus::Critical,
            &mut reasons,
            remote_executor_critical_reason(remote_executor.token_configured).to_string(),
        );
    }

    if event_transport.relay_fallback_active {
        escalate(
            &mut observed_status,
            RuntimeGuardrailStatus::Critical,
            &mut reasons,
            "event relay target is running in fallback mode".to_string(),
        );
    }

    let event_bus = ctx
        .shared_get::<SharedEventBus>()
        .and_then(|shared| shared.0.backpressure().map(|bp| bp.metrics()))
        .map(|metrics| {
            let state = match metrics.state {
                BackpressureState::Normal => RuntimeGuardrailStatus::Ok,
                BackpressureState::Warning => RuntimeGuardrailStatus::Degraded,
                BackpressureState::Critical => RuntimeGuardrailStatus::Critical,
            };

            if state == RuntimeGuardrailStatus::Degraded {
                escalate(
                    &mut observed_status,
                    RuntimeGuardrailStatus::Degraded,
                    &mut reasons,
                    format!(
                        "event bus backpressure warning: depth {}/{}",
                        metrics.current_depth, metrics.max_depth
                    ),
                );
            } else if state == RuntimeGuardrailStatus::Critical {
                escalate(
                    &mut observed_status,
                    RuntimeGuardrailStatus::Critical,
                    &mut reasons,
                    format!(
                        "event bus backpressure critical: depth {}/{}",
                        metrics.current_depth, metrics.max_depth
                    ),
                );
            }

            EventBusGuardrailSnapshot {
                backpressure_enabled: true,
                current_depth: metrics.current_depth,
                max_depth: metrics.max_depth,
                state,
                events_rejected: metrics.events_rejected,
                warning_count: metrics.warning_count,
                critical_count: metrics.critical_count,
            }
        })
        .unwrap_or(EventBusGuardrailSnapshot {
            backpressure_enabled: false,
            current_depth: 0,
            max_depth: 0,
            state: RuntimeGuardrailStatus::Ok,
            events_rejected: 0,
            warning_count: 0,
            critical_count: 0,
        });

    let status = match policy.rollout {
        RuntimeGuardrailRollout::Enforce => observed_status,
        RuntimeGuardrailRollout::Observe => {
            if observed_status == RuntimeGuardrailStatus::Ok {
                RuntimeGuardrailStatus::Ok
            } else {
                RuntimeGuardrailStatus::Degraded
            }
        }
    };

    RuntimeGuardrailSnapshot {
        status,
        observed_status,
        rollout: policy.rollout,
        host_mode: runtime_host_mode_label(&settings.runtime.host_mode).to_string(),
        runtime_dependencies_enabled: !settings.runtime.is_registry_only(),
        reasons,
        rate_limits,
        event_bus,
        event_transport,
        remote_executor,
    }
}

fn runtime_host_mode_label(mode: &RuntimeHostMode) -> &'static str {
    match mode {
        RuntimeHostMode::Full => "full",
        RuntimeHostMode::RegistryOnly => "registry_only",
        RuntimeHostMode::Api => "api",
        RuntimeHostMode::AdminSsr => "admin_ssr",
        RuntimeHostMode::StorefrontSsr => "storefront_ssr",
        RuntimeHostMode::Worker => "worker",
    }
}

async fn collect_remote_executor_snapshot(
    ctx: &ServerRuntimeContext,
    settings: &RustokSettings,
) -> RemoteExecutorGuardrailSnapshot {
    let config = &settings.registry.remote_executor;
    if !config.enabled || settings.runtime.is_registry_only() {
        return RemoteExecutorGuardrailSnapshot {
            enabled: config.enabled,
            token_configured: config
                .shared_token
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty()),
            lease_ttl_ms: config.lease_ttl_ms,
            requeue_scan_interval_ms: config.requeue_scan_interval_ms,
            active_claims: 0,
            expired_claims: 0,
            state: RuntimeGuardrailStatus::Ok,
        };
    }

    let (active_claims, expired_claims, lease_snapshot_available) =
        match RegistryGovernanceService::new(ctx.db_clone())
            .remote_validation_runner_snapshot()
            .await
        {
            Ok(snapshot) => (snapshot.active_claims, snapshot.expired_claims, true),
            Err(_) => (0, 0, false),
        };
    let token_configured = config
        .shared_token
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    let state =
        remote_executor_guardrail_state(token_configured, lease_snapshot_available, expired_claims);

    RemoteExecutorGuardrailSnapshot {
        enabled: true,
        token_configured,
        lease_ttl_ms: config.lease_ttl_ms,
        requeue_scan_interval_ms: config.requeue_scan_interval_ms,
        active_claims,
        expired_claims,
        state,
    }
}

fn remote_executor_guardrail_state(
    token_configured: bool,
    lease_snapshot_available: bool,
    expired_claims: u64,
) -> RuntimeGuardrailStatus {
    if !token_configured || !lease_snapshot_available {
        RuntimeGuardrailStatus::Critical
    } else if expired_claims > 0 {
        RuntimeGuardrailStatus::Degraded
    } else {
        RuntimeGuardrailStatus::Ok
    }
}

fn remote_executor_critical_reason(token_configured: bool) -> &'static str {
    if token_configured {
        "remote executor could not read owner-issued validation lease observability facts"
    } else {
        "remote executor is enabled but missing shared token configuration"
    }
}

#[cfg(test)]
mod remote_executor_guardrail_tests {
    use super::*;

    #[test]
    fn owner_snapshot_failure_is_critical_and_distinct_from_missing_token() {
        assert_eq!(
            remote_executor_guardrail_state(true, false, 0),
            RuntimeGuardrailStatus::Critical
        );
        assert_eq!(
            remote_executor_critical_reason(true),
            "remote executor could not read owner-issued validation lease observability facts"
        );
        assert_eq!(
            remote_executor_guardrail_state(false, true, 0),
            RuntimeGuardrailStatus::Critical
        );
        assert_eq!(
            remote_executor_critical_reason(false),
            "remote executor is enabled but missing shared token configuration"
        );
        assert_eq!(
            remote_executor_guardrail_state(true, true, 1),
            RuntimeGuardrailStatus::Degraded
        );
        assert_eq!(
            remote_executor_guardrail_state(true, true, 0),
            RuntimeGuardrailStatus::Ok
        );
    }
}

async fn collect_rate_limit_snapshot(
    namespace: RateLimitNamespace,
    limiter: &crate::middleware::rate_limit::RateLimiter,
    policy: &RuntimeGuardrailPolicy,
) -> RateLimitGuardrailSnapshot {
    let stats = limiter.get_stats().await;
    let healthy = limiter.check_backend_health().await.is_ok();
    let namespace_policy = policy.namespace_policy(namespace);
    let state = if !stats.distributed
        && stats.total_entries >= namespace_policy.memory_critical_entries
    {
        RuntimeGuardrailStatus::Critical
    } else if !stats.distributed && stats.total_entries >= namespace_policy.memory_warning_entries {
        RuntimeGuardrailStatus::Degraded
    } else {
        RuntimeGuardrailStatus::Ok
    };

    RateLimitGuardrailSnapshot {
        namespace: namespace.as_str(),
        backend: limiter.backend_kind(),
        distributed: stats.distributed,
        policy: RateLimitPolicySnapshot {
            enabled: limiter.enabled(),
            max_requests: limiter.max_requests(),
            window_seconds: limiter.window_secs(),
            trusted_auth_dimensions: limiter
                .uses_trusted_auth_dimensions(namespace_policy.trusted_auth_dimensions),
            memory_warning_entries: namespace_policy.memory_warning_entries,
            memory_critical_entries: namespace_policy.memory_critical_entries,
        },
        active_clients: stats.active_clients,
        total_entries: stats.total_entries,
        healthy,
        state,
    }
}

#[derive(Debug, Clone)]
struct RuntimeGuardrailPolicy {
    rollout: RuntimeGuardrailRollout,
    api_policy: RateLimitNamespacePolicy,
    auth_policy: RateLimitNamespacePolicy,
    oauth_policy: RateLimitNamespacePolicy,
}

#[derive(Debug, Clone, Copy)]
struct RateLimitNamespacePolicy {
    trusted_auth_dimensions: bool,
    memory_warning_entries: usize,
    memory_critical_entries: usize,
}

impl RuntimeGuardrailPolicy {
    fn namespace_policy(&self, namespace: RateLimitNamespace) -> RateLimitNamespacePolicy {
        match namespace {
            RateLimitNamespace::Auth => self.auth_policy,
            RateLimitNamespace::Oauth => self.oauth_policy,
            // Search has a separate limiter but uses the API quota and memory budgets.
            RateLimitNamespace::Api | RateLimitNamespace::Search => self.api_policy,
        }
    }
}

fn runtime_guardrail_policy_from_settings(settings: &RustokSettings) -> RuntimeGuardrailPolicy {
    let guardrails = settings.runtime.guardrails.clone();
    let thresholds = guardrails.rate_limit_memory_thresholds;

    RuntimeGuardrailPolicy {
        rollout: match guardrails.rollout {
            GuardrailRolloutMode::Observe => RuntimeGuardrailRollout::Observe,
            GuardrailRolloutMode::Enforce => RuntimeGuardrailRollout::Enforce,
        },
        api_policy: RateLimitNamespacePolicy {
            trusted_auth_dimensions: settings.rate_limit.trusted_auth_dimensions,
            memory_warning_entries: thresholds.api_warning_entries,
            memory_critical_entries: thresholds.api_critical_entries,
        },
        auth_policy: RateLimitNamespacePolicy {
            trusted_auth_dimensions: settings.rate_limit.trusted_auth_dimensions,
            memory_warning_entries: thresholds.auth_warning_entries,
            memory_critical_entries: thresholds.auth_critical_entries,
        },
        oauth_policy: RateLimitNamespacePolicy {
            trusted_auth_dimensions: settings.rate_limit.trusted_auth_dimensions,
            memory_warning_entries: thresholds.oauth_warning_entries,
            memory_critical_entries: thresholds.oauth_critical_entries,
        },
    }
}

fn escalate(
    current: &mut RuntimeGuardrailStatus,
    next: RuntimeGuardrailStatus,
    reasons: &mut Vec<String>,
    reason: String,
) {
    if !reasons.iter().any(|existing| existing == &reason) {
        reasons.push(reason);
    }

    if severity_rank(next) > severity_rank(*current) {
        *current = next;
    }
}

fn severity_rank(status: RuntimeGuardrailStatus) -> u8 {
    match status {
        RuntimeGuardrailStatus::Ok => 0,
        RuntimeGuardrailStatus::Degraded => 1,
        RuntimeGuardrailStatus::Critical => 2,
    }
}

#[cfg(test)]
mod host_mode_tests {
    use super::{
        RuntimeGuardrailStatus, collect_rate_limit_snapshot, collect_runtime_guardrail_snapshot,
        runtime_guardrail_policy_from_settings, runtime_host_mode_label,
    };
    use crate::common::settings::{RuntimeHostMode, RustokSettings};
    use crate::middleware::rate_limit::{RateLimitConfig, RateLimitNamespace, RateLimiter};
    use crate::services::server_runtime_context::ServerRuntimeContext;
    use std::sync::Arc;

    #[tokio::test]
    async fn guardrails_report_effective_auth_dimension_policy() {
        let mut settings = RustokSettings::default();
        for configured in [false, true] {
            settings.rate_limit.trusted_auth_dimensions = configured;
            let policy = runtime_guardrail_policy_from_settings(&settings);
            for namespace in RateLimitNamespace::ALL {
                let expected = configured && !matches!(namespace, RateLimitNamespace::Auth);
                let limiter =
                    RateLimiter::new_with_namespace(RateLimitConfig::default(), namespace.as_str());
                let snapshot = collect_rate_limit_snapshot(namespace, &limiter, &policy).await;
                assert_eq!(snapshot.policy.trusted_auth_dimensions, expected);
            }
        }
    }

    #[tokio::test]
    async fn guardrails_report_missing_then_saturated_search_limiter() {
        let mut settings = RustokSettings::default();
        settings.rate_limit.enabled = true;
        settings
            .runtime
            .guardrails
            .rate_limit_memory_thresholds
            .api_warning_entries = 1;
        settings
            .runtime
            .guardrails
            .rate_limit_memory_thresholds
            .api_critical_entries = 2;
        settings.registry.remote_executor.enabled = false;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);

        for namespace in [
            RateLimitNamespace::Api,
            RateLimitNamespace::Auth,
            RateLimitNamespace::Oauth,
        ] {
            namespace.publish(
                &ctx,
                Arc::new(RateLimiter::new_with_namespace(
                    RateLimitConfig::default(),
                    namespace.as_str(),
                )),
            );
        }
        let snapshot = collect_runtime_guardrail_snapshot(&ctx).await;
        assert_eq!(snapshot.observed_status, RuntimeGuardrailStatus::Critical);
        assert!(
            snapshot
                .reasons
                .iter()
                .any(|reason| reason == "search rate limiter is not initialized")
        );

        let search = Arc::new(RateLimiter::new_with_namespace(
            RateLimitConfig::default(),
            "search",
        ));
        for client in ["one", "two"] {
            search.check_rate_limit(client).await.unwrap();
        }
        RateLimitNamespace::Search.publish(&ctx, search);
        let snapshot = collect_runtime_guardrail_snapshot(&ctx).await;
        let namespaces: Vec<_> = snapshot
            .rate_limits
            .iter()
            .map(|entry| entry.namespace)
            .collect();
        assert_eq!(namespaces, ["api", "auth", "oauth", "search"]);
        assert_eq!(
            snapshot.rate_limits[3].state,
            RuntimeGuardrailStatus::Critical
        );
        assert!(
            snapshot
                .reasons
                .iter()
                .any(|reason| reason == "search rate-limit memory saturation critical: 2 entries")
        );

        let mut settings = RustokSettings::default();
        settings.rate_limit.enabled = true;
        settings.runtime.host_mode = RuntimeHostMode::RegistryOnly;
        let registry = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);
        let registry_snapshot = collect_runtime_guardrail_snapshot(&registry).await;
        assert!(
            !registry_snapshot
                .reasons
                .iter()
                .any(|reason| reason.contains("rate limiter is not initialized"))
        );
    }

    #[test]
    fn runtime_guardrails_report_the_exact_host_mode() {
        let cases = [
            (RuntimeHostMode::Full, "full"),
            (RuntimeHostMode::RegistryOnly, "registry_only"),
            (RuntimeHostMode::Api, "api"),
            (RuntimeHostMode::AdminSsr, "admin_ssr"),
            (RuntimeHostMode::StorefrontSsr, "storefront_ssr"),
            (RuntimeHostMode::Worker, "worker"),
        ];

        for (mode, expected) in cases {
            assert_eq!(runtime_host_mode_label(&mode), expected);
        }
    }
}
