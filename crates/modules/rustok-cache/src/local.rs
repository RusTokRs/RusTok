//! Bounded, typed, process-local cache storage.
//!
//! Local entries are not a distributed authority and do not participate in
//! Redis failover or namespace rotation. Owners must fence reads and fills
//! against their own invalidation state before returning authoritative data.

use std::future::Future;
use std::hash::Hash;
use std::sync::Arc;
use std::time::{Duration, Instant};

use moka::{Expiry, future::Cache};

use crate::backend_lifecycle::ValueBackendAdmission;
use crate::{CacheLoadSource, CacheService, MIN_CACHE_BACKEND_TTL};
use rustok_cache_ports::{CacheBackendError, CacheResult};

/// Service-managed, bounded typed values. Owners supply the generation in K
/// and must recheck that generation after a read. Clones share one store.
#[derive(Clone)]
pub struct SnapshotCache<K, V>
where
    K: Eq + Hash + Send + Sync + 'static,
    V: Clone + Send + Sync + 'static,
{
    admission: Arc<ValueBackendAdmission>,
    values: LocalCache<(u64, K), V>,
    deadline: fn(&V) -> Option<u64>,
}

#[derive(Debug, thiserror::Error)]
pub enum SnapshotError<E> {
    #[error(transparent)]
    Cache(#[from] CacheBackendError),
    #[error("snapshot load failed: {0}")]
    Load(Arc<E>),
}

impl CacheService {
    /// Cache decoded projections under the runtime's value-backend lifecycle.
    /// The source's absolute deadline can shorten, but never extend, the TTL.
    pub fn snapshot_cache<K, V>(
        &self,
        ttl: Duration,
        max_weight_bytes: u64,
        weigher: impl Fn(&K, &V) -> u32 + Send + Sync + 'static,
        deadline: fn(&V) -> Option<u64>,
    ) -> SnapshotCache<K, V>
    where
        K: Eq + Hash + Send + Sync + 'static,
        V: Clone + Send + Sync + 'static,
    {
        SnapshotCache {
            admission: self.value_backend_admission(),
            values: LocalCache::weighted(ttl, max_weight_bytes, move |(_, key), value| {
                weigher(key, value).saturating_add(std::mem::size_of::<u64>() as u32)
            }),
            deadline,
        }
    }
}

impl<K, V> SnapshotCache<K, V>
where
    K: Eq + Hash + Clone + Send + Sync + 'static,
    V: Clone + Send + Sync + 'static,
{
    fn expired(&self, value: &V) -> CacheResult<bool> {
        let Some(deadline) = (self.deadline)(value) else {
            return Ok(false);
        };
        let now = crate::clock::unix_time_millis().map_err(|e| CacheBackendError(e.to_string()))?;
        Ok(now >= deadline)
    }

    /// Only successful fills are retained. The loader can use the same service
    /// without holding a read lease across external I/O or nested cache calls.
    pub async fn try_get_with<E>(
        &self,
        key: K,
        load: impl Future<Output = Result<V, E>>,
    ) -> Result<(V, CacheLoadSource), SnapshotError<E>>
    where
        E: Send + Sync + 'static,
    {
        let key = {
            let _lease = self.admission.admit()?;
            let key = (self.admission.activation_revision(), key);
            if let Some(value) = self.values.get(&key).await {
                if !self.expired(&value)? {
                    self.admission.ensure_active()?;
                    return Ok((value, CacheLoadSource::Hit));
                }
                self.values.invalidate(&key).await;
            }
            key
        };

        let mut source = CacheLoadSource::Coalesced;
        let value = self
            .values
            .try_get_with(key.clone(), async {
                source = CacheLoadSource::Filled;
                load.await
            })
            .await;
        let _lease = self.admission.admit()?;
        if self.admission.activation_revision() != key.0 {
            return Err(CacheBackendError("snapshot target changed during load".into()).into());
        }
        let value = value.map_err(SnapshotError::Load)?;
        if self.expired(&value)? {
            self.values.invalidate(&key).await;
            return Err(CacheBackendError("snapshot expired during load".into()).into());
        }
        Ok((value, source))
    }

    /// Physical eviction follows the owner's generation rotation. Invalidation
    /// must remain possible during quiescence, independent of read admission.
    pub async fn invalidate(&self, key: &K) {
        self.values
            .invalidate(&(self.admission.activation_revision(), key.clone()))
            .await;
    }

    pub async fn invalidate_all(&self) {
        self.values.invalidate_all().await;
    }

    pub fn entry_count(&self) -> u64 {
        self.values.entry_count()
    }
}

/// Independent local cache instance. Cloning shares its storage and
/// in-flight load coalescing; constructing another instance does not.
pub struct LocalCache<K, V> {
    inner: Cache<K, V>,
}

impl<K, V> Clone for LocalCache<K, V>
where
    K: Eq + Hash + Send + Sync + 'static,
    V: Clone + Send + Sync + 'static,
{
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl<K, V> LocalCache<K, V>
where
    K: Eq + Hash + Send + Sync + 'static,
    V: Clone + Send + Sync + 'static,
{
    /// Fixed TTL from insertion/update and a byte-weighted capacity.
    pub fn weighted(
        ttl: Duration,
        max_weight_bytes: u64,
        weigher: impl Fn(&K, &V) -> u32 + Send + Sync + 'static,
    ) -> Self {
        Self {
            inner: Cache::builder()
                .time_to_live(local_ttl(ttl))
                .weigher(move |key, value| weigher(key, value).max(1))
                .max_capacity(local_capacity(max_weight_bytes))
                .build(),
        }
    }

    /// Value-dependent TTL from insertion/update. A hit does not extend it.
    /// Useful for shorter-lived negative results without separate storage.
    pub fn weighted_with_value_ttl(
        max_weight_bytes: u64,
        weigher: impl Fn(&K, &V) -> u32 + Send + Sync + 'static,
        ttl: impl Fn(&V) -> Duration + Send + Sync + 'static,
    ) -> Self {
        Self {
            inner: Cache::builder()
                .expire_after(ValueTtl(ttl))
                .weigher(move |key, value| weigher(key, value).max(1))
                .max_capacity(local_capacity(max_weight_bytes))
                .build(),
        }
    }

    pub async fn get(&self, key: &K) -> Option<V> {
        self.inner.get(key).await
    }

    pub async fn insert(&self, key: K, value: V) {
        self.inner.insert(key, value).await;
    }

    /// Concurrent misses for the same key share one successful load.
    /// Errors are not cached; retain the original typed error.
    pub async fn try_get_with<E>(
        &self,
        key: K,
        load: impl Future<Output = Result<V, E>>,
    ) -> Result<V, Arc<E>>
    where
        E: Send + Sync + 'static,
    {
        self.inner.try_get_with(key, load).await
    }

    /// Physical eviction is not an admission fence for an in-flight load.
    pub async fn invalidate(&self, key: &K) {
        self.inner.invalidate(key).await;
        self.inner.run_pending_tasks().await;
    }

    /// Publish a local clear without awaiting cache maintenance.
    /// Rotate the owner's admission fence first. This is suitable for
    /// synchronous invalidation boundaries and does not drain in-flight loads.
    pub fn invalidate_all_now(&self) {
        self.inner.invalidate_all();
    }

    /// Clear local storage and settle pending cache maintenance.
    pub async fn invalidate_all(&self) {
        self.invalidate_all_now();
        self.settle_maintenance().await;
    }

    /// Settle deferred eviction and accounting work; not a loader barrier.
    pub async fn settle_maintenance(&self) {
        self.inner.run_pending_tasks().await;
    }

    /// Approximate entry count, subject to asynchronous cache maintenance.
    pub fn entry_count(&self) -> u64 {
        self.inner.entry_count()
    }
}

fn local_ttl(ttl: Duration) -> Duration {
    if ttl.is_zero() {
        tracing::error!("Local cache TTL is zero; applying minimum cache TTL");
    }
    ttl.max(MIN_CACHE_BACKEND_TTL)
}

fn local_capacity(capacity: u64) -> u64 {
    if capacity == 0 {
        tracing::error!("Local cache capacity is zero; applying minimum capacity");
    }
    capacity.max(1)
}

struct ValueTtl<F>(F);

impl<K, V, F> Expiry<K, V> for ValueTtl<F>
where
    F: Fn(&V) -> Duration + Send + Sync + 'static,
{
    fn expire_after_create(&self, _key: &K, value: &V, _created_at: Instant) -> Option<Duration> {
        Some(local_ttl((self.0)(value)))
    }

    fn expire_after_update(
        &self,
        _key: &K,
        value: &V,
        _updated_at: Instant,
        _duration_until_expiry: Option<Duration>,
    ) -> Option<Duration> {
        Some(local_ttl((self.0)(value)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn managed_snapshots_coalesce_and_follow_the_service_lifecycle() {
        use crate::CacheDeploymentMode;
        let service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
        let cache = service.snapshot_cache(
            Duration::from_secs(60),
            4096,
            |_: &u64, _: &u64| 8,
            |_| None,
        );
        let other = cache.clone();
        let calls = AtomicUsize::new(0);
        let load = || async {
            calls.fetch_add(1, Ordering::Relaxed);
            tokio::task::yield_now().await;
            Ok::<_, &'static str>(7)
        };
        let (a, b) = tokio::join!(cache.try_get_with(1, load()), other.try_get_with(1, load()));
        assert_eq!(a.unwrap().0, 7);
        assert_eq!(b.unwrap().0, 7);
        assert_eq!(
            other.try_get_with(1, load()).await.unwrap().1,
            CacheLoadSource::Hit
        );
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        let pause = service
            .quiesce_value_backends(Duration::from_secs(1))
            .await
            .unwrap();
        assert!(matches!(
            cache.try_get_with(1, load()).await,
            Err(SnapshotError::Cache(_))
        ));
        drop(pause);
        let target = service
            .prepare_value_backend_target(CacheDeploymentMode::Memory, None)
            .await
            .unwrap();
        service
            .activate_memory_value_backend_target(target, Duration::from_secs(1))
            .await
            .unwrap();
        assert_eq!(
            other.try_get_with(1, load()).await.unwrap().1,
            CacheLoadSource::Filled
        );
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        let late = cache
            .try_get_with(2, async {
                service.retire_value_backends();
                Ok::<_, &'static str>(8)
            })
            .await;
        assert!(matches!(late, Err(SnapshotError::Cache(_))));
        assert!(matches!(
            other.try_get_with(1, load()).await,
            Err(SnapshotError::Cache(_))
        ));
    }

    #[tokio::test]
    async fn managed_snapshots_reject_expired_and_failed_fills_and_retry() {
        let service = CacheService::from_url(None);
        let cache = service.snapshot_cache(
            Duration::from_secs(60),
            4096,
            |_: &u64, _: &u64| 8,
            |deadline| Some(*deadline),
        );
        assert!(matches!(
            cache.try_get_with(1, async { Ok::<_, &str>(1) }).await,
            Err(SnapshotError::Cache(_))
        ));
        assert!(matches!(
            cache
                .try_get_with(1, async { Err::<u64, _>("unavailable") })
                .await,
            Err(SnapshotError::Load(_))
        ));
        assert_eq!(
            cache
                .try_get_with(1, async { Ok::<_, &str>(u64::MAX) })
                .await
                .unwrap()
                .0,
            u64::MAX
        );
    }

    #[tokio::test]
    async fn clones_share_storage_but_independent_instances_do_not() {
        let cache = LocalCache::weighted(Duration::from_secs(60), 64, |_: &u64, _: &u64| 8);
        let independent = LocalCache::weighted(Duration::from_secs(60), 64, |_: &u64, _: &u64| 8);
        let clone = cache.clone();
        cache.insert(1, 7).await;
        assert_eq!(clone.get(&1).await, Some(7));
        assert_eq!(independent.get(&1).await, None);
        clone.invalidate(&1).await;
        assert_eq!(cache.get(&1).await, None);
        cache.insert(2, 9).await;
        clone.invalidate_all().await;
        assert_eq!(cache.get(&2).await, None);
    }

    #[tokio::test]
    async fn synchronous_clear_is_visible_before_maintenance() {
        let cache = LocalCache::weighted(Duration::from_secs(60), 64, |_: &u64, _: &u64| 8);
        let clone = cache.clone();
        cache.insert(1, 7).await;
        cache.settle_maintenance().await;
        assert_eq!(clone.get(&1).await, Some(7));
        clone.invalidate_all_now();
        assert_eq!(cache.get(&1).await, None);
        cache.settle_maintenance().await;
        assert_eq!(clone.entry_count(), 0);
    }

    #[tokio::test]
    async fn coalesced_load_preserves_typed_errors_and_does_not_cache_them() {
        let cache = LocalCache::weighted(Duration::from_secs(60), 64, |_: &u64, _: &u64| 8);
        let attempts = AtomicUsize::new(0);
        let load = || async {
            attempts.fetch_add(1, Ordering::Relaxed);
            tokio::task::yield_now().await;
            Ok::<_, &'static str>(7)
        };
        let (first, second) =
            tokio::join!(cache.try_get_with(1, load()), cache.try_get_with(1, load()));
        assert_eq!(first.unwrap(), 7);
        assert_eq!(second.unwrap(), 7);
        assert_eq!(attempts.load(Ordering::Relaxed), 1);
        let error = cache
            .try_get_with(2, async { Err::<u64, _>("owner failed") })
            .await;
        assert_eq!(*error.unwrap_err(), "owner failed");
        assert_eq!(cache.get(&2).await, None);
        assert_eq!(
            cache
                .try_get_with(2, async { Ok::<_, &'static str>(9) })
                .await
                .unwrap(),
            9
        );
    }

    #[test]
    fn value_ttl_preserves_negative_and_positive_expiration() {
        let expiry = ValueTtl(|value: &bool| Duration::from_secs(if *value { 60 } else { 10 }));
        let now = Instant::now();
        assert_eq!(
            expiry.expire_after_create(&1_u64, &false, now),
            Some(Duration::from_secs(10))
        );
        assert_eq!(
            expiry.expire_after_update(&1_u64, &true, now, Some(Duration::from_secs(2))),
            Some(Duration::from_secs(60))
        );
    }
}
