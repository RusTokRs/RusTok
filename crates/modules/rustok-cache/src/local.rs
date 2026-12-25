//! Runtime-managed snapshot cache; independent local storage lives in Cache embedded.
//!
//! Local entries are not a distributed authority and do not participate in
//! Redis failover or namespace rotation. Owners must fence reads and fills
//! against their own invalidation state before returning authoritative data.

use std::future::Future;
use std::hash::Hash;
use std::sync::Arc;
use std::time::Duration;

use rustok_cache_embedded::LocalCache;

use crate::backend_lifecycle::ValueBackendAdmission;
use crate::{CacheLoadSource, CacheService};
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
}
