use std::sync::{Mutex, OnceLock};
#[cfg(feature = "redis-cache")]
use std::time::Duration;

use prometheus::IntGauge;
use prometheus::core::{Collector, Desc};
use prometheus::proto::MetricFamily;

use crate::CacheService;

#[cfg(feature = "redis-cache")]
const REDIS_STATUS_TIMEOUT: Duration = Duration::from_secs(2);
#[cfg(any(feature = "redis-cache", test))]
const MAX_REDIS_STATUS_ERROR_BYTES: usize = 512;

static REDIS_STATUS_COLLECTOR: OnceLock<Mutex<Option<RedisStatusCollector>>> = OnceLock::new();

/// Precise Redis lifecycle status. Configuration, client construction and live connectivity are
/// deliberately separate so an invalid URL or failed client initialization cannot appear as
/// "Redis not configured" or healthy memory-only operation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RedisCacheStatus {
    /// Legacy field name: true if Redis is requested, including explicit Redis mode without a URL.
    pub url_present: bool,
    pub client_initialized: bool,
    /// Pure transport reachability: a connection and a `PONG` succeeded.
    pub connectivity_healthy: bool,
    pub last_error: Option<String>,
    /// Backend generations that still need a trusted shared snapshot.
    pub generation_recovery_pending: usize,
    /// Why generation or local fallback reconciliation failed even though Redis answered.
    ///
    /// Kept separate from `connectivity_healthy` so an operator can tell "Redis is down" from
    /// "Redis is up but recovery is incomplete" instead of chasing a network incident.
    pub recovery_error: Option<String>,
}

impl RedisCacheStatus {
    /// Readiness view: configured Redis must be reachable *and* fully recovered.
    pub fn is_healthy(&self) -> bool {
        if !self.url_present {
            return true;
        }
        self.client_initialized
            && self.connectivity_healthy
            && self.recovery_error.is_none()
            && self.generation_recovery_pending == 0
    }

    /// Diagnostic view that ignores recovery backlog and reports transport reachability only.
    pub fn is_connectivity_healthy(&self) -> bool {
        !self.url_present || (self.client_initialized && self.connectivity_healthy)
    }

    pub fn is_degraded(&self) -> bool {
        self.url_present && !self.is_healthy()
    }
}

/// Render lifecycle metrics without URL, host or error labels.
pub fn format_redis_cache_status_prometheus_metrics(status: &RedisCacheStatus) -> String {
    format!(
        "rustok_cache_redis_url_present {url_present}\n\
         rustok_cache_redis_client_initialized {client_initialized}\n\
         rustok_cache_redis_connectivity_healthy {connectivity_healthy}\n\
         rustok_cache_redis_degraded {degraded}\n\
         rustok_cache_redis_generation_recovery_pending {recovery_pending}\n\
         rustok_cache_redis_generation_recovery_failed {recovery_failed}\n",
        url_present = u8::from(status.url_present),
        client_initialized = u8::from(status.client_initialized),
        connectivity_healthy = u8::from(status.connectivity_healthy),
        degraded = u8::from(status.is_degraded()),
        recovery_pending = status.generation_recovery_pending,
        recovery_failed = u8::from(status.recovery_error.is_some()),
    )
}

impl CacheService {
    pub fn redis_configuration_present(&self) -> bool {
        self.redis_required()
    }

    pub fn redis_client_initialized(&self) -> bool {
        self.has_redis()
    }

    pub async fn redis_status(&self) -> RedisCacheStatus {
        let status = self.compute_redis_status().await;
        record_redis_status(&status);
        status
    }

    async fn compute_redis_status(&self) -> RedisCacheStatus {
        let url_present = self.redis_configuration_present();
        let client_initialized = self.redis_client_initialized();
        if !url_present {
            return RedisCacheStatus {
                url_present: false,
                client_initialized: false,
                connectivity_healthy: false,
                last_error: None,
                generation_recovery_pending: 0,
                recovery_error: None,
            };
        }
        if !client_initialized {
            let last_error = if self.redis_url().is_none() {
                "Redis mode requires a configured target".to_string()
            } else if cfg!(feature = "redis-cache") {
                "Redis URL is configured but the client could not be initialized".to_string()
            } else {
                "Redis URL is configured but this build has no Redis client (`redis-cache` feature is disabled)".to_string()
            };
            return RedisCacheStatus {
                url_present: true,
                client_initialized: false,
                connectivity_healthy: false,
                last_error: Some(last_error),
                generation_recovery_pending: 0,
                recovery_error: None,
            };
        }

        #[cfg(feature = "redis-cache")]
        {
            let Some(client) = self.redis_client() else {
                return RedisCacheStatus {
                    url_present: true,
                    client_initialized: false,
                    connectivity_healthy: false,
                    last_error: Some("Redis client disappeared after initialization".to_string()),
                    generation_recovery_pending: 0,
                    recovery_error: None,
                };
            };
            let connection = tokio::time::timeout(
                REDIS_STATUS_TIMEOUT,
                client.get_multiplexed_async_connection(),
            )
            .await;
            let mut connection = match connection {
                Ok(Ok(connection)) => connection,
                Ok(Err(_)) => {
                    return degraded_status("Redis connection failed".into());
                }
                Err(_) => {
                    return degraded_status(format!(
                        "Redis connection timed out after {} ms",
                        REDIS_STATUS_TIMEOUT.as_millis()
                    ));
                }
            };
            match tokio::time::timeout(
                REDIS_STATUS_TIMEOUT,
                redis::cmd("PING").query_async::<String>(&mut connection),
            )
            .await
            {
                Ok(Ok(response)) if response == "PONG" => {
                    // Redis answered, so transport connectivity is healthy. Recovery and local-state
                    // reconciliation are separate outcomes: a failure there must degrade readiness
                    // without pretending the transport is down.
                    self.verify_recovered_state().await
                }
                // Replies and SDK errors can contain backend-supplied text or
                // credentials. A health report exposes only the failure category.
                Ok(Ok(_)) => degraded_status("Redis PING returned an unexpected response".into()),
                Ok(Err(_)) => degraded_status("Redis PING failed".into()),
                Err(_) => degraded_status(format!(
                    "Redis PING timed out after {} ms",
                    REDIS_STATUS_TIMEOUT.as_millis()
                )),
            }
        }

        #[cfg(not(feature = "redis-cache"))]
        {
            RedisCacheStatus {
                url_present,
                client_initialized,
                connectivity_healthy: false,
                last_error: Some(
                    "Redis URL is configured but rustok-cache was built without redis-cache"
                        .to_string(),
                ),
                generation_recovery_pending: 0,
                recovery_error: None,
            }
        }
    }

    /// Reconcile degradation-aware local state and recover untrusted backend generations.
    ///
    /// Runs only after a successful `PING`: clearing local fail-closed state or trusting a shared
    /// generation is safe exactly then. Both outcomes are reported separately from connectivity.
    #[cfg(feature = "redis-cache")]
    async fn verify_recovered_state(&self) -> RedisCacheStatus {
        let mut recovery_errors = Vec::new();
        let mut reconciled = true;

        if self.reconcile_local_state().await.is_err() {
            reconciled = false;
            recovery_errors.push("local fallback reconciliation failed");
        }

        let report = self.recover_registered_backend_generations().await;
        if report.error.is_some() {
            recovery_errors.push("shared generation recovery failed or remains pending");
        }

        let recovery_error = if recovery_errors.is_empty() {
            None
        } else {
            Some(bounded_error(recovery_errors.join("; ")))
        };
        tracing::debug!(
            reconciled,
            recovered = report.recovered,
            pending = report.pending,
            recovery_failed = recovery_error.is_some(),
            "Verified cache recovery state after a successful Redis PING"
        );

        RedisCacheStatus {
            url_present: true,
            client_initialized: true,
            connectivity_healthy: true,
            last_error: recovery_error.clone(),
            generation_recovery_pending: report.pending,
            recovery_error,
        }
    }

    pub async fn redis_status_prometheus_metrics(&self) -> String {
        format_redis_cache_status_prometheus_metrics(&self.redis_status().await)
    }
}

#[derive(Clone)]
struct RedisStatusCollector {
    url_present: IntGauge,
    client_initialized: IntGauge,
    connectivity_healthy: IntGauge,
    degraded: IntGauge,
    generation_recovery_pending: IntGauge,
    generation_recovery_failed: IntGauge,
}

impl RedisStatusCollector {
    fn new() -> Result<Self, prometheus::Error> {
        Ok(Self {
            url_present: IntGauge::new(
                "rustok_cache_redis_url_present",
                "Whether a Redis URL is configured for the cache runtime",
            )?,
            client_initialized: IntGauge::new(
                "rustok_cache_redis_client_initialized",
                "Whether the configured Redis cache client initialized successfully",
            )?,
            connectivity_healthy: IntGauge::new(
                "rustok_cache_redis_connectivity_healthy",
                "Whether the Redis cache client currently passes connectivity checks",
            )?,
            degraded: IntGauge::new(
                "rustok_cache_redis_degraded",
                "Whether Redis is configured but unavailable or unhealthy",
            )?,
            generation_recovery_pending: IntGauge::new(
                "rustok_cache_redis_generation_recovery_pending",
                "Backend generations that still need a trusted shared Redis snapshot",
            )?,
            generation_recovery_failed: IntGauge::new(
                "rustok_cache_redis_generation_recovery_failed",
                "Whether generation or local state recovery failed although Redis answered",
            )?,
        })
    }

    fn update(&self, status: &RedisCacheStatus) {
        self.url_present.set(status.url_present as i64);
        self.client_initialized
            .set(status.client_initialized as i64);
        self.connectivity_healthy
            .set(status.connectivity_healthy as i64);
        self.degraded.set(status.is_degraded() as i64);
        self.generation_recovery_pending
            .set(status.generation_recovery_pending as i64);
        self.generation_recovery_failed
            .set(status.recovery_error.is_some() as i64);
    }
}

impl Collector for RedisStatusCollector {
    fn desc(&self) -> Vec<&Desc> {
        let mut descriptions = Vec::new();
        descriptions.extend(self.url_present.desc());
        descriptions.extend(self.client_initialized.desc());
        descriptions.extend(self.connectivity_healthy.desc());
        descriptions.extend(self.degraded.desc());
        descriptions.extend(self.generation_recovery_pending.desc());
        descriptions.extend(self.generation_recovery_failed.desc());
        descriptions
    }

    fn collect(&self) -> Vec<MetricFamily> {
        let mut metrics = Vec::new();
        metrics.extend(self.url_present.collect());
        metrics.extend(self.client_initialized.collect());
        metrics.extend(self.connectivity_healthy.collect());
        metrics.extend(self.degraded.collect());
        metrics.extend(self.generation_recovery_pending.collect());
        metrics.extend(self.generation_recovery_failed.collect());
        metrics
    }
}

fn record_redis_status(status: &RedisCacheStatus) {
    let collector = REDIS_STATUS_COLLECTOR.get_or_init(|| Mutex::new(None));
    let mut collector = collector
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if collector.is_none() {
        let Ok(candidate) = RedisStatusCollector::new() else {
            return;
        };
        if rustok_telemetry::register_runtime_collector(Box::new(candidate.clone())).is_ok() {
            *collector = Some(candidate);
        }
    }
    if let Some(collector) = collector.as_ref() {
        collector.update(status);
    }
}

#[cfg(feature = "redis-cache")]
fn degraded_status(error: String) -> RedisCacheStatus {
    RedisCacheStatus {
        url_present: true,
        client_initialized: true,
        connectivity_healthy: false,
        last_error: Some(bounded_error(error)),
        generation_recovery_pending: 0,
        recovery_error: None,
    }
}

#[cfg(any(feature = "redis-cache", test))]
fn bounded_error(error: String) -> String {
    if error.len() <= MAX_REDIS_STATUS_ERROR_BYTES {
        return error;
    }
    let mut boundary = MAX_REDIS_STATUS_ERROR_BYTES;
    while !error.is_char_boundary(boundary) {
        boundary -= 1;
    }
    format!("{}…", &error[..boundary])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_redis_configuration_is_healthy_memory_only_status() {
        let status = RedisCacheStatus::default();
        assert!(!status.url_present);
        assert!(!status.client_initialized);
        assert!(!status.connectivity_healthy);
        assert!(status.last_error.is_none());
        assert!(status.is_healthy());
    }

    #[tokio::test]
    async fn explicit_memory_mode_ignores_even_an_explicit_redis_target() {
        let service = CacheService::from_mode(
            crate::CacheDeploymentMode::Memory,
            Some("redis://unused:6379/0"),
        );
        assert!(service.redis_url().is_none());
        assert!(!service.redis_configuration_present());
        assert!(!service.redis_client_initialized());
        assert!(service.redis_status().await.is_healthy());
        assert_eq!(
            service.settings_projection().mode,
            crate::DEFAULT_CACHE_MODE
        );
    }

    #[cfg(feature = "redis-cache")]
    #[tokio::test]
    async fn invalid_redis_url_is_configured_but_not_initialized() {
        let service = CacheService::from_url(Some("://invalid-redis-url"));
        let status = service.redis_status().await;
        assert!(status.url_present);
        assert!(!status.client_initialized);
        assert!(!status.connectivity_healthy);
        assert!(status.is_degraded());
        assert!(
            status
                .last_error
                .as_deref()
                .unwrap_or_default()
                .contains("could not be initialized")
        );
    }

    #[test]
    fn recovery_backlog_degrades_readiness_not_connectivity() {
        let status = RedisCacheStatus {
            url_present: true,
            client_initialized: true,
            connectivity_healthy: true,
            last_error: None,
            generation_recovery_pending: 2,
            recovery_error: None,
        };
        assert!(
            status.is_connectivity_healthy(),
            "a successful PING is a transport fact"
        );
        assert!(
            !status.is_healthy(),
            "recovery backlog must degrade readiness"
        );
        assert!(status.is_degraded());

        let metrics = format_redis_cache_status_prometheus_metrics(&status);
        assert!(
            metrics.contains("rustok_cache_redis_generation_recovery_pending 2"),
            "operators must see the backlog without chasing a network incident: {metrics}"
        );
        assert!(metrics.contains("rustok_cache_redis_connectivity_healthy 1"));

        let failed = RedisCacheStatus {
            recovery_error: Some("generation recovery rejected".to_string()),
            generation_recovery_pending: 0,
            ..status
        };
        assert!(!failed.is_healthy());
        assert!(failed.is_connectivity_healthy());
        assert!(
            format_redis_cache_status_prometheus_metrics(&failed)
                .contains("rustok_cache_redis_generation_recovery_failed 1")
        );
    }

    #[test]
    fn redis_metrics_are_label_free_and_separate_lifecycle_phases() {
        let metrics = format_redis_cache_status_prometheus_metrics(&RedisCacheStatus {
            url_present: true,
            client_initialized: false,
            connectivity_healthy: false,
            last_error: Some("redacted".to_string()),
            generation_recovery_pending: 0,
            recovery_error: None,
        });
        assert!(metrics.contains("rustok_cache_redis_url_present 1"));
        assert!(metrics.contains("rustok_cache_redis_client_initialized 0"));
        assert!(metrics.contains("rustok_cache_redis_connectivity_healthy 0"));
        assert!(metrics.contains("rustok_cache_redis_degraded 1"));
        assert!(!metrics.contains("redacted"));
        assert!(!metrics.contains('{'));
    }

    #[test]
    fn runtime_collector_reaches_the_shared_telemetry_registry() {
        rustok_telemetry::init_metrics(true).unwrap();
        record_redis_status(&RedisCacheStatus {
            url_present: true,
            client_initialized: false,
            connectivity_healthy: false,
            last_error: Some("must not be exported".to_string()),
            generation_recovery_pending: 0,
            recovery_error: None,
        });
        let metrics = rustok_telemetry::render_metrics().unwrap();
        assert!(metrics.contains("rustok_cache_redis_url_present 1"));
        assert!(metrics.contains("rustok_cache_redis_client_initialized 0"));
        assert!(metrics.contains("rustok_cache_redis_degraded 1"));
        assert!(!metrics.contains("must not be exported"));
    }

    #[test]
    fn redis_error_text_is_bounded_on_utf8_boundary() {
        let bounded = bounded_error("é".repeat(MAX_REDIS_STATUS_ERROR_BYTES));
        assert!(bounded.len() <= MAX_REDIS_STATUS_ERROR_BYTES + '…'.len_utf8());
        assert!(bounded.is_char_boundary(bounded.len()));
    }
}
