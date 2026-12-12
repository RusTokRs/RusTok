use std::sync::Arc;
use std::time::Duration;

#[cfg(any(feature = "redis-cache", test))]
use async_trait::async_trait;
use rustok_core::{CacheBackend, InMemoryCacheBackend};
#[cfg(any(feature = "redis-cache", test))]
use rustok_core::{CacheCompareAndSetOutcome, CacheStats};

#[cfg(feature = "redis-cache")]
use rustok_core::{CircuitBreaker, CircuitBreakerConfig, CircuitBreakerError};
#[cfg(feature = "redis-cache")]
use tokio::sync::Mutex as AsyncMutex;

#[cfg(feature = "redis-cache")]
use crate::fallback::DegradationAwareFallbackBackend;
use crate::instrumentation::InstrumentedCacheBackend as SharedInstrumentedCacheBackend;
use crate::{CacheBackendOptions, CacheService};

#[cfg(feature = "redis-cache")]
const SHARED_REDIS_OPERATION_TIMEOUT: Duration = Duration::from_secs(2);

#[cfg(feature = "redis-cache")]
const SHARED_REDIS_COMPARE_AND_SET_SCRIPT: &str = r#"
local current = redis.call('GET', KEYS[1])
if not current or current ~= ARGV[1] then
    return 0
end
local ttl = tonumber(ARGV[3])
if ttl <= 0 then
    redis.call('DEL', KEYS[1])
else
    redis.call('PSETEX', KEYS[1], ttl, ARGV[2])
end
return 1
"#;

/// Redis backend constructed from the client already owned by `CacheService`.
///
/// The connection manager is initialized lazily inside the same operation timeout and circuit
/// breaker that protect commands. A Redis outage during server startup therefore remains visible
/// through health while bounded local fallback stays available, and the existing backend can
/// connect automatically after Redis recovers instead of becoming a permanent memory-only cache.
#[cfg(feature = "redis-cache")]
pub(crate) struct SharedClientRedisCacheBackend {
    client: redis::Client,
    manager: AsyncMutex<Option<redis::aio::ConnectionManager>>,
    prefix: String,
    ttl: Duration,
    operation_timeout: Duration,
    circuit_breaker: Arc<CircuitBreaker>,
}

#[cfg(feature = "redis-cache")]
impl SharedClientRedisCacheBackend {
    pub(crate) async fn new(
        client: redis::Client,
        prefix: impl Into<String>,
        ttl: Duration,
        circuit_breaker: CircuitBreakerConfig,
    ) -> rustok_core::Result<Self> {
        Self::with_timeout(
            client,
            prefix,
            ttl,
            circuit_breaker,
            SHARED_REDIS_OPERATION_TIMEOUT,
        )
    }

    fn with_timeout(
        client: redis::Client,
        prefix: impl Into<String>,
        ttl: Duration,
        circuit_breaker: CircuitBreakerConfig,
        operation_timeout: Duration,
    ) -> rustok_core::Result<Self> {
        if operation_timeout.is_zero() {
            return Err(rustok_core::Error::Cache(
                "shared Redis operation timeout must be greater than zero".to_string(),
            ));
        }

        Ok(Self {
            client,
            manager: AsyncMutex::new(None),
            prefix: prefix.into(),
            ttl,
            operation_timeout,
            circuit_breaker: Arc::new(CircuitBreaker::new(circuit_breaker)),
        })
    }

    async fn connection_manager(&self) -> rustok_core::Result<redis::aio::ConnectionManager> {
        let mut state = self.manager.lock().await;
        if let Some(manager) = state.as_ref() {
            return Ok(manager.clone());
        }

        let manager = self
            .client
            .get_connection_manager()
            .await
            .map_err(|error| rustok_core::Error::Cache(error.to_string()))?;
        *state = Some(manager.clone());
        Ok(manager)
    }

    async fn reset_connection_manager(&self) {
        let mut state = self.manager.lock().await;
        *state = None;
    }

    fn redis_key(&self, key: &str) -> String {
        if self.prefix.is_empty() {
            key.to_string()
        } else {
            format!("{}:{key}", self.prefix)
        }
    }
}

#[cfg(feature = "redis-cache")]
#[async_trait]
impl CacheBackend for SharedClientRedisCacheBackend {
    async fn health(&self) -> rustok_core::Result<()> {
        let timeout = self.operation_timeout;
        self.circuit_breaker
            .call(|| async move {
                let outcome = shared_redis_timeout(timeout, async move {
                    let mut manager = self.connection_manager().await?;
                    let pong = redis::cmd("PING")
                        .query_async::<String>(&mut manager)
                        .await
                        .map_err(|error| rustok_core::Error::Cache(error.to_string()))?;
                    if pong == "PONG" {
                        Ok(())
                    } else {
                        Err(rustok_core::Error::Cache(format!(
                            "unexpected Redis PING response: {pong}"
                        )))
                    }
                })
                .await;
                if outcome.is_err() {
                    self.reset_connection_manager().await;
                }
                outcome
            })
            .await
            .map_err(shared_circuit_error)
    }

    async fn get(&self, key: &str) -> rustok_core::Result<Option<Vec<u8>>> {
        let redis_key = self.redis_key(key);
        let timeout = self.operation_timeout;
        self.circuit_breaker
            .call(|| async move {
                let outcome = shared_redis_timeout(timeout, async move {
                    let mut manager = self.connection_manager().await?;
                    redis::cmd("GET")
                        .arg(redis_key)
                        .query_async::<Option<Vec<u8>>>(&mut manager)
                        .await
                        .map_err(|error| rustok_core::Error::Cache(error.to_string()))
                })
                .await;
                if outcome.is_err() {
                    self.reset_connection_manager().await;
                }
                outcome
            })
            .await
            .map_err(shared_circuit_error)
    }

    async fn set(&self, key: String, value: Vec<u8>) -> rustok_core::Result<()> {
        self.set_with_ttl(key, value, self.ttl).await
    }

    async fn set_with_ttl(
        &self,
        key: String,
        value: Vec<u8>,
        ttl: Duration,
    ) -> rustok_core::Result<()> {
        let Some(ttl_millis) = ttl_millis(ttl) else {
            return self.invalidate(&key).await;
        };
        let redis_key = self.redis_key(&key);
        let timeout = self.operation_timeout;
        self.circuit_breaker
            .call(|| async move {
                let outcome = shared_redis_timeout(timeout, async move {
                    let mut manager = self.connection_manager().await?;
                    redis::cmd("SET")
                        .arg(redis_key)
                        .arg(value)
                        .arg("PX")
                        .arg(ttl_millis)
                        .query_async::<()>(&mut manager)
                        .await
                        .map_err(|error| rustok_core::Error::Cache(error.to_string()))
                })
                .await;
                if outcome.is_err() {
                    self.reset_connection_manager().await;
                }
                outcome
            })
            .await
            .map_err(shared_circuit_error)
    }

    async fn compare_and_set(
        &self,
        key: &str,
        expected: &[u8],
        value: Vec<u8>,
        ttl: Option<Duration>,
    ) -> rustok_core::Result<CacheCompareAndSetOutcome> {
        let redis_key = self.redis_key(key);
        let expected = expected.to_vec();
        let ttl_millis = ttl_millis(ttl.unwrap_or(self.ttl)).unwrap_or(0);
        let timeout = self.operation_timeout;
        self.circuit_breaker
            .call(|| async move {
                let outcome = shared_redis_timeout(timeout, async move {
                    let mut manager = self.connection_manager().await?;
                    let applied = redis::cmd("EVAL")
                        .arg(SHARED_REDIS_COMPARE_AND_SET_SCRIPT)
                        .arg(1)
                        .arg(redis_key)
                        .arg(expected)
                        .arg(value)
                        .arg(ttl_millis)
                        .query_async::<i64>(&mut manager)
                        .await
                        .map_err(|error| rustok_core::Error::Cache(error.to_string()))?;
                    match applied {
                        1 => Ok(CacheCompareAndSetOutcome::Applied),
                        0 => Ok(CacheCompareAndSetOutcome::Mismatch),
                        other => Err(rustok_core::Error::Cache(format!(
                            "unexpected shared Redis compare-and-set response: {other}"
                        ))),
                    }
                })
                .await;
                if outcome.is_err() {
                    self.reset_connection_manager().await;
                }
                outcome
            })
            .await
            .map_err(shared_circuit_error)
    }

    async fn invalidate(&self, key: &str) -> rustok_core::Result<()> {
        let redis_key = self.redis_key(key);
        let timeout = self.operation_timeout;
        self.circuit_breaker
            .call(|| async move {
                let outcome = shared_redis_timeout(timeout, async move {
                    let mut manager = self.connection_manager().await?;
                    redis::cmd("DEL")
                        .arg(redis_key)
                        .query_async::<()>(&mut manager)
                        .await
                        .map_err(|error| rustok_core::Error::Cache(error.to_string()))
                })
                .await;
                if outcome.is_err() {
                    self.reset_connection_manager().await;
                }
                outcome
            })
            .await
            .map_err(shared_circuit_error)
    }

    fn stats(&self) -> CacheStats {
        CacheStats::default()
    }
}

impl CacheService {
    /// Create an entry-count backend from the Redis client owned by this service.
    ///
    /// This is the migration-safe replacement for factories that reconstruct a Redis client
    /// from `redis_url`. It preserves fallback and instrumentation behavior. Logical keys are
    /// transparently scoped by a monotonic backend generation, so namespace invalidation does not
    /// require scanning Redis or enumerating process-local entries.
    pub async fn backend_shared_client(
        &self,
        prefix: &str,
        ttl: Duration,
        max_capacity: u64,
    ) -> Arc<dyn CacheBackend> {
        self.backend_shared_client_with_options(
            prefix,
            ttl,
            max_capacity,
            self.default_backend_options().clone(),
        )
        .await
    }

    pub async fn backend_shared_client_with_options(
        &self,
        prefix: &str,
        ttl: Duration,
        max_capacity: u64,
        options: CacheBackendOptions,
    ) -> Arc<dyn CacheBackend> {
        self.shared_value_backend(prefix, ttl, max_capacity, false, options)
            .await
    }

    /// The single admission and construction path for deployment-selected value caches.
    pub(crate) async fn shared_value_backend(
        &self,
        prefix: &str,
        ttl: Duration,
        max_capacity: u64,
        weighted: bool,
        options: CacheBackendOptions,
    ) -> Arc<dyn CacheBackend> {
        tracing::debug!(
            prefix = %prefix,
            weighted,
            ttl_ms = ttl.as_millis(),
            max_capacity = max_capacity,
            metrics_enabled = options.metrics_enabled,
            "Obtaining shared cache backend"
        );
        let (ttl, max_capacity) = self.validated_backend_configuration(prefix, ttl, max_capacity);
        let key = crate::service::SharedBackendKey {
            prefix: prefix.to_string(),
            ttl,
            max_capacity,
            weighted,
            metrics_enabled: options.metrics_enabled,
            #[cfg(feature = "redis-cache")]
            redis_circuit_breaker: options.redis_circuit_breaker.clone(),
        };

        self.shared_backend_slot(key.clone(), || async {
            self.build_shared_value_backend(&key).await
        }).await
    }

    /// Canonical target factory shared by construction and local activation.
    pub(crate) async fn build_shared_value_backend(
        &self,
        key: &crate::service::SharedBackendKey,
    ) -> Arc<dyn CacheBackend> {
        let options = CacheBackendOptions {
            metrics_enabled: key.metrics_enabled,
            #[cfg(feature = "redis-cache")]
            redis_circuit_breaker: key.redis_circuit_breaker.clone(),
        };
        let prefix = key.prefix.as_str();
        let backend = self
            .raw_value_backend(prefix, key.ttl, key.max_capacity, key.weighted, &options)
            .await;
        let backend = self.wrap_generation_aware_backend(prefix, backend).await;
        let backend = self.wrap_generation_recovery_health(prefix, backend);
        if options.metrics_enabled {
            Arc::new(SharedInstrumentedCacheBackend::new(prefix, backend))
        } else {
            backend
        }
    }

    async fn raw_value_backend(
        &self,
        prefix: &str,
        ttl: Duration,
        max_capacity: u64,
        weighted: bool,
        options: &CacheBackendOptions,
    ) -> Arc<dyn CacheBackend> {
        #[cfg(not(feature = "redis-cache"))]
        let _ = (prefix, options);

        let memory = Arc::new(if weighted {
            InMemoryCacheBackend::new_weighted(ttl, max_capacity)
        } else {
            InMemoryCacheBackend::new(ttl, max_capacity)
        });

        #[cfg(feature = "redis-cache")]
        if let Some(client) = self.redis_client().cloned() {
            match SharedClientRedisCacheBackend::new(
                client,
                prefix,
                ttl,
                options.redis_circuit_breaker.clone(),
            )
            .await
            {
                Ok(redis) => {
                    return Arc::new(DegradationAwareFallbackBackend::new(
                        Arc::new(redis),
                        memory,
                    ));
                }
                Err(error) => {
                    tracing::warn!(%error, prefix, "Redis cache backend initialization failed; using memory backend");
                }
            }
        }

        memory
    }
}

#[cfg(feature = "redis-cache")]
fn ttl_millis(ttl: Duration) -> Option<u64> {
    if ttl.is_zero() {
        return None;
    }
    let millis = ttl.as_millis();
    Some(if millis == 0 {
        1
    } else {
        millis.min(i64::MAX as u128) as u64
    })
}

#[cfg(feature = "redis-cache")]
async fn shared_redis_timeout<T, F>(timeout: Duration, future: F) -> rustok_core::Result<T>
where
    F: std::future::Future<Output = rustok_core::Result<T>>,
{
    let timeout_message = format!(
        "shared Redis cache operation timed out after {} ms",
        timeout.as_millis()
    );
    match tokio::time::timeout(timeout, future).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => {
            if error.to_string().to_lowercase().contains("timed out") {
                Err(rustok_core::Error::Cache(timeout_message))
            } else {
                Err(error)
            }
        }
        Err(_) => Err(rustok_core::Error::Cache(timeout_message)),
    }
}

#[cfg(feature = "redis-cache")]
fn shared_circuit_error(error: CircuitBreakerError<rustok_core::Error>) -> rustok_core::Error {
    match error {
        CircuitBreakerError::Open => {
            rustok_core::Error::Cache("Redis unavailable (circuit breaker open)".to_string())
        }
        CircuitBreakerError::Upstream(error) => error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    struct FailingInvalidationBackend;

    #[async_trait]
    impl CacheBackend for FailingInvalidationBackend {
        async fn health(&self) -> rustok_core::Result<()> {
            Ok(())
        }

        async fn get(&self, _key: &str) -> rustok_core::Result<Option<Vec<u8>>> {
            Ok(None)
        }

        async fn set(&self, _key: String, _value: Vec<u8>) -> rustok_core::Result<()> {
            Ok(())
        }

        async fn set_with_ttl(
            &self,
            _key: String,
            _value: Vec<u8>,
            _ttl: Duration,
        ) -> rustok_core::Result<()> {
            Ok(())
        }

        async fn invalidate(&self, _key: &str) -> rustok_core::Result<()> {
            Err(rustok_core::Error::Cache(
                "simulated invalidation failure".to_string(),
            ))
        }

        fn stats(&self) -> CacheStats {
            CacheStats::default()
        }
    }

    #[tokio::test]
    async fn shared_client_factory_preserves_memory_contract_without_redis() {
        let service = CacheService::from_url(None);
        let backend = service
            .backend_shared_client("shared-test", Duration::from_secs(60), 16)
            .await;

        assert!(backend.get("missing").await.unwrap().is_none());
        backend
            .set("present".to_string(), b"value".to_vec())
            .await
            .unwrap();
        assert_eq!(
            backend.get("present").await.unwrap(),
            Some(b"value".to_vec())
        );
        assert_eq!(backend.stats().entries, 1);
    }

    #[tokio::test]
    async fn shared_client_factory_exposes_atomic_cas_without_redis() {
        let service = CacheService::from_url(None);
        let backend = service
            .backend_shared_client("shared-cas", Duration::from_secs(60), 16)
            .await;
        backend
            .set("key".to_string(), b"old".to_vec())
            .await
            .unwrap();

        assert_eq!(
            backend
                .compare_and_set("key", b"old", b"new".to_vec(), None)
                .await
                .unwrap(),
            CacheCompareAndSetOutcome::Applied
        );
        assert_eq!(backend.get("key").await.unwrap(), Some(b"new".to_vec()));
    }

    #[tokio::test]
    async fn shared_instrumentation_counts_only_successful_invalidations() {
        let backend = SharedInstrumentedCacheBackend::new(
            "shared-failing-invalidation",
            Arc::new(FailingInvalidationBackend),
        );

        assert!(backend.invalidate("key").await.is_err());
        assert_eq!(backend.stats().evictions, 0);
    }

    #[tokio::test]
    async fn shared_value_factory_preserves_distinct_capacity_policies() {
        let service = CacheService::from_mode(crate::CacheDeploymentMode::Memory, None);
        let prefix = format!("capacity-policy:{}", Uuid::new_v4());
        let ttl = Duration::from_secs(60);
        let entries = service.backend(&prefix, ttl, 4096).await;
        let weighted = service.backend_weighted(&prefix, ttl, 4096).await;
        let weighted_again = service.clone().backend_weighted(&prefix, ttl, 4096).await;

        assert!(!Arc::ptr_eq(&entries, &weighted));
        assert!(Arc::ptr_eq(&weighted, &weighted_again));
        assert_eq!(service.shared_backend_construction_count(), 2);

        for backend in [&entries, &weighted] {
            backend.set("key".into(), b"old".to_vec()).await.unwrap();
        }
        let epoch = weighted.write_epoch();
        crate::observe_cache_backend_generation(&prefix, 1).unwrap();
        assert_eq!(entries.get("key").await.unwrap(), None);
        assert_eq!(weighted.get("key").await.unwrap(), None);
        assert!(weighted.set_at_epoch(epoch, "key".into(), b"old".to_vec(), None).await.is_err());
    }

    #[tokio::test]
    async fn standard_factory_switches_namespace_on_generation_change() {
        let service = CacheService::from_url(None);
        let prefix = format!("shared-generation:{}", Uuid::new_v4().simple());
        let backend = service
            .backend_shared_client(&prefix, Duration::from_secs(60), 16)
            .await;
        backend
            .set("key".to_string(), b"old".to_vec())
            .await
            .unwrap();
        assert_eq!(backend.get("key").await.unwrap(), Some(b"old".to_vec()));

        crate::observe_cache_backend_generation(&prefix, 1).unwrap();
        assert_eq!(backend.get("key").await.unwrap(), None);
    }

    #[cfg(feature = "redis-cache")]
    #[tokio::test]
    async fn configured_redis_outage_remains_visible_and_local_writes_stay_bounded() {
        let service = CacheService::from_url(Some("redis://127.0.0.1:1/"));
        let options = service.default_backend_options().clone();
        let backend = service
            .raw_value_backend("startup-outage", Duration::from_secs(30), 16, false, &options)
            .await;

        assert!(backend.health().await.is_err());
        backend
            .set("key".to_string(), b"local".to_vec())
            .await
            .unwrap();
        assert_eq!(backend.get("key").await.unwrap(), Some(b"local".to_vec()));
    }

    #[cfg(feature = "redis-cache")]
    #[test]
    fn shared_backend_ttl_preserves_positive_sub_millisecond_values() {
        assert_eq!(ttl_millis(Duration::from_nanos(1)), Some(1));
        assert_eq!(ttl_millis(Duration::from_micros(999)), Some(1));
    }

    #[cfg(feature = "redis-cache")]
    #[test]
    fn shared_backend_ttl_clamps_to_redis_signed_range() {
        assert_eq!(
            ttl_millis(Duration::new(u64::MAX, 999_999_999)),
            Some(i64::MAX as u64)
        );
    }

    #[cfg(feature = "redis-cache")]
    #[test]
    fn shared_redis_cas_script_is_conditional_and_binary_safe() {
        assert!(SHARED_REDIS_COMPARE_AND_SET_SCRIPT.contains("current ~= ARGV[1]"));
        assert!(SHARED_REDIS_COMPARE_AND_SET_SCRIPT.contains("PSETEX"));
        assert!(SHARED_REDIS_COMPARE_AND_SET_SCRIPT.contains("DEL"));
    }
}
