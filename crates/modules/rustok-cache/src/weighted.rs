use std::sync::Arc;
use std::time::Duration;

use rustok_cache_ports::CacheBackend;
#[cfg(test)]
use rustok_cache_ports::{CacheBackendError, CacheResult};

use rustok_core::InMemoryCacheBackend;

use crate::instrumentation::InstrumentedCacheBackend as InstrumentedWeightedCacheBackend;
use crate::{CacheBackendOptions, CacheService};

impl CacheService {
    /// Create a backend whose in-process capacity is measured in bytes rather than entries.
    ///
    /// Redis remains the shared primary when configured. The local fallback uses Moka's
    /// weighted capacity and accounts for cache key bytes, serialized payload bytes and
    /// per-entry metadata. This is the preferred factory for variable-size documents. Logical
    /// keys are transparently scoped by the same monotonic generation contract as entry-count
    /// backends, so namespace rotation works uniformly for large tenant/document caches.
    pub async fn backend_weighted(
        &self,
        prefix: &str,
        ttl: Duration,
        max_weight_bytes: u64,
    ) -> Arc<dyn CacheBackend> {
        self.backend_weighted_with_options(
            prefix,
            ttl,
            max_weight_bytes,
            self.default_backend_options().clone(),
        )
        .await
    }

    /// Create a byte-weighted backend with per-call backend options.
    pub async fn backend_weighted_with_options(
        &self,
        prefix: &str,
        ttl: Duration,
        max_weight_bytes: u64,
        options: CacheBackendOptions,
    ) -> Arc<dyn CacheBackend> {
        self.shared_value_backend(prefix, ttl, max_weight_bytes, true, options)
            .await
    }

    /// Create a pure byte-weighted in-memory backend.
    pub fn memory_backend_weighted(
        &self,
        ttl: Duration,
        max_weight_bytes: u64,
    ) -> Arc<dyn CacheBackend> {
        let (ttl, max_weight_bytes) =
            self.validated_backend_configuration("memory-weighted", ttl, max_weight_bytes);
        let backend = Arc::new(InMemoryCacheBackend::new_weighted(ttl, max_weight_bytes));
        if self.default_backend_options().metrics_enabled {
            Arc::new(InstrumentedWeightedCacheBackend::new(
                "memory-weighted",
                backend,
            ))
        } else {
            backend
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use rustok_cache_ports::{CacheCompareAndSetOutcome, CacheStats};
    use uuid::Uuid;

    struct FailingInvalidationBackend;

    #[async_trait]
    impl CacheBackend for FailingInvalidationBackend {
        async fn health(&self) -> CacheResult<()> {
            Ok(())
        }

        async fn get(&self, _key: &str) -> CacheResult<Option<Vec<u8>>> {
            Ok(None)
        }

        async fn set(&self, _key: String, _value: Vec<u8>) -> CacheResult<()> {
            Ok(())
        }

        async fn set_with_ttl(
            &self,
            _key: String,
            _value: Vec<u8>,
            _ttl: Duration,
        ) -> CacheResult<()> {
            Ok(())
        }

        async fn invalidate(&self, _key: &str) -> CacheResult<()> {
            Err(CacheBackendError(
                "simulated invalidation failure".to_string(),
            ))
        }

        fn stats(&self) -> CacheStats {
            CacheStats::default()
        }
    }

    #[tokio::test]
    async fn weighted_memory_factory_preserves_instrumentation_contract() {
        let service = CacheService::from_url(None);
        let backend = service.memory_backend_weighted(Duration::from_secs(60), 4096);

        assert!(backend.get("missing").await.unwrap().is_none());
        backend
            .set("present".to_string(), b"value".to_vec())
            .await
            .unwrap();
        assert_eq!(
            backend.get("present").await.unwrap(),
            Some(b"value".to_vec())
        );

        let stats = backend.stats();
        assert_eq!(stats.misses, 1);
        assert_eq!(stats.hits, 1);
        assert_eq!(stats.entries, 1);
    }

    #[tokio::test]
    async fn weighted_instrumentation_counts_only_successful_invalidations() {
        let backend = InstrumentedWeightedCacheBackend::new(
            "weighted-failing-invalidation",
            Arc::new(FailingInvalidationBackend),
        );

        assert!(backend.invalidate("key").await.is_err());
        assert_eq!(backend.stats().evictions, 0);
    }

    #[tokio::test]
    async fn weighted_memory_factory_delegates_atomic_cas() {
        let service = CacheService::from_url(None);
        let backend = service.memory_backend_weighted(Duration::from_secs(60), 4096);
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
    }

    #[tokio::test]
    async fn weighted_factory_switches_namespace_on_generation_change() {
        let service = CacheService::from_url(None);
        let prefix = format!("weighted-generation:{}", Uuid::new_v4().simple());
        let backend = service
            .backend_weighted(&prefix, Duration::from_secs(60), 4096)
            .await;
        backend
            .set("key".to_string(), b"old".to_vec())
            .await
            .unwrap();
        assert_eq!(backend.get("key").await.unwrap(), Some(b"old".to_vec()));

        crate::observe_cache_backend_generation(&prefix, 1).unwrap();
        assert_eq!(backend.get("key").await.unwrap(), None);
    }
}
