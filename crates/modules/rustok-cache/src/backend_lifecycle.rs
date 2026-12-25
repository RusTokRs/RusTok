//! Runtime-owned handles for deployment-selected value caches.
//!
//! A shared admission barrier tracks construction and backend I/O. The
//! target mutex is only held while taking a snapshot, never across I/O.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use rustok_cache_ports::{
    CacheBackend, CacheBackendError, CacheCompareAndSetOutcome, CacheResult, CacheStats,
    CacheWriteEpoch,
};
use tokio::sync::{
    Mutex as AsyncMutex, OwnedMutexGuard, OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock,
    watch,
};
use uuid::Uuid;

pub(crate) const VALUE_BACKENDS_RETIRED: &str = "cache value backend lifecycle is retired";

/// Shared by every managed handle and construction in one service registry.
/// Read leases are cancellation-safe; exclusive access proves local quiescence.
pub(crate) struct ValueBackendAdmission {
    // Readable by managed snapshots without locking the backend registry.
    activation_revision: AtomicU64,
    retired: watch::Sender<bool>,
    operations: Arc<RwLock<()>>,
    transition: Arc<AsyncMutex<()>>,
}

impl Default for ValueBackendAdmission {
    fn default() -> Self {
        Self {
            activation_revision: AtomicU64::new(0),
            retired: watch::channel(false).0,
            operations: Arc::new(RwLock::new(())),
            transition: Arc::new(AsyncMutex::new(())),
        }
    }
}

/// Exclusive local drain; dropping it reopens admission unless retired.
/// No target or distributed capability is changed by this guard.
#[must_use = "dropping the drain guard reopens value backend admission"]
pub struct ValueBackendQuiescence {
    _exclusive: OwnedRwLockWriteGuard<()>,
    _transition: OwnedMutexGuard<()>,
    owner: Arc<ValueBackendAdmission>,
}

impl ValueBackendQuiescence {
    /// Publish only after all replacements, under the exclusive admission barrier.
    pub(crate) fn publish_activation(&self, revision: u64) {
        self.owner
            .activation_revision
            .store(revision, Ordering::Release);
    }
}

impl ValueBackendAdmission {
    pub(crate) fn activation_revision(&self) -> u64 {
        self.activation_revision.load(Ordering::Acquire)
    }

    pub(crate) fn is_retired(&self) -> bool {
        *self.retired.borrow()
    }

    pub(crate) fn retire(&self) {
        self.retired.send_replace(true);
    }

    pub(crate) fn ensure_active(&self) -> CacheResult<()> {
        if self.is_retired() {
            return Err(CacheBackendError(VALUE_BACKENDS_RETIRED.to_string()));
        }
        Ok(())
    }

    pub(crate) fn admit(&self) -> CacheResult<OwnedRwLockReadGuard<()>> {
        self.ensure_active()?;
        let lease = Arc::clone(&self.operations).try_read_owned().map_err(|_| {
            CacheBackendError("cache value backend admission is closed".to_string())
        })?;
        self.ensure_active()?;
        Ok(lease)
    }

    /// Construction and invalidation wait for reversible admission rather than
    /// losing a retained handle or an invalidation on rollback. Retirement
    /// wakes queued callers even if the transition owner has not released its guard.
    pub(crate) async fn admit_waiting(&self) -> CacheResult<OwnedRwLockReadGuard<()>> {
        let mut retired = self.retired.subscribe();
        self.ensure_active()?;
        let lease = tokio::select! {
            biased;
            _ = retired.changed() => return Err(CacheBackendError(VALUE_BACKENDS_RETIRED.into())),
            lease = Arc::clone(&self.operations).read_owned() => lease,
        };
        self.ensure_active()?;
        Ok(lease)
    }

    pub(crate) async fn quiesce(
        self: &Arc<Self>,
        timeout: Duration,
    ) -> CacheResult<ValueBackendQuiescence> {
        let mut retired = self.retired.subscribe();
        self.ensure_active()?;
        let transition = Arc::clone(&self.transition).try_lock_owned().map_err(|_| {
            CacheBackendError("another cache value backend transition is in progress".into())
        })?;
        // The fair writer reservation blocks new read leases while queued.
        // Cancellation or timeout releases both reservation and ownership.
        let exclusive = tokio::select! {
            biased;
            _ = retired.changed() => return Err(CacheBackendError(VALUE_BACKENDS_RETIRED.into())),
            result = tokio::time::timeout(timeout, Arc::clone(&self.operations).write_owned()) =>
                result.map_err(|_| CacheBackendError("cache value backend quiescence timed out".into()))?,
        };
        self.ensure_active()?;
        Ok(ValueBackendQuiescence {
            _exclusive: exclusive,
            _transition: transition,
            owner: Arc::clone(self),
        })
    }

    /// Only terminally closed admission may be drained without an activation owner.
    pub(crate) async fn wait_retired(&self) -> CacheResult<()> {
        if !self.is_retired() {
            return Err(CacheBackendError(
                "cache value backend admission is still active".to_string(),
            ));
        }
        let _exclusive = self.operations.write().await;
        Ok(())
    }
}

#[derive(Clone)]
pub(crate) struct ValueBackendTarget {
    backend: Arc<dyn CacheBackend>,
    activation: Uuid,
}

impl ValueBackendTarget {
    pub(crate) fn new(backend: Arc<dyn CacheBackend>) -> Self {
        Self {
            backend,
            activation: Uuid::new_v4(),
        }
    }

    fn write_epoch(&self) -> Option<CacheWriteEpoch> {
        self.backend.write_epoch().map(|mut epoch| {
            epoch.activation = Some(self.activation);
            epoch
        })
    }

    /// Strip the outer activation fence only after verifying it belongs to this
    /// target. The inner namespace fence is then checked by its own backend.
    fn inner_epoch(&self, epoch: Option<CacheWriteEpoch>) -> Option<CacheWriteEpoch> {
        let mut epoch = epoch?;
        if epoch.activation != Some(self.activation) {
            return None;
        }
        epoch.activation = None;
        Some(epoch)
    }
}

pub(crate) struct ManagedValueBackend {
    target: Mutex<Option<ValueBackendTarget>>,
    admission: Arc<ValueBackendAdmission>,
}

// Field order keeps the target alive only while the operation lease is held.
struct AdmittedTarget {
    target: ValueBackendTarget,
    _lease: OwnedRwLockReadGuard<()>,
}

impl ManagedValueBackend {
    pub(crate) fn new(
        target: Arc<dyn CacheBackend>,
        admission: Arc<ValueBackendAdmission>,
    ) -> Self {
        Self {
            target: Mutex::new(Some(ValueBackendTarget::new(target))),
            admission,
        }
    }

    fn target(&self) -> CacheResult<AdmittedTarget> {
        self.target_with_lease(self.admission.admit()?)
    }

    fn target_with_lease(&self, lease: OwnedRwLockReadGuard<()>) -> CacheResult<AdmittedTarget> {
        let target = self
            .target
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .ok_or_else(|| CacheBackendError(VALUE_BACKENDS_RETIRED.to_string()))?;
        self.admission.ensure_active()?;
        Ok(AdmittedTarget {
            target,
            _lease: lease,
        })
    }

    fn finish<T>(&self, result: CacheResult<T>) -> CacheResult<T> {
        self.admission.ensure_active()?;
        result
    }

    /// Called only under this registry's exclusive barrier and registry lock.
    /// Publication is infallible after preparation; old backends are dropped
    /// outside the registry lock.
    pub(crate) fn replace_quiesced_target(
        &self,
        target: ValueBackendTarget,
        barrier: &ValueBackendQuiescence,
    ) -> Option<Arc<dyn CacheBackend>> {
        debug_assert!(Arc::ptr_eq(&self.admission, &barrier.owner));
        debug_assert!(!self.admission.is_retired());
        self.target
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .replace(target)
            .map(|old| old.backend)
    }

    /// Release the registry's target after the shared admission fence closes.
    /// An operation already admitted retains its target until its lease settles.
    pub(crate) fn release_retired_target(&self) {
        debug_assert!(self.admission.is_retired());
        let target = self
            .target
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        drop(target);
    }
}

#[async_trait]
impl CacheBackend for ManagedValueBackend {
    async fn health(&self) -> CacheResult<()> {
        let admitted = self.target()?;
        self.finish(admitted.target.backend.health().await)
    }

    async fn get(&self, key: &str) -> CacheResult<Option<Vec<u8>>> {
        let admitted = self.target()?;
        self.finish(admitted.target.backend.get(key).await)
    }

    async fn set(&self, key: String, value: Vec<u8>) -> CacheResult<()> {
        let admitted = self.target()?;
        self.finish(admitted.target.backend.set(key, value).await)
    }

    async fn set_with_ttl(&self, key: String, value: Vec<u8>, ttl: Duration) -> CacheResult<()> {
        let admitted = self.target()?;
        self.finish(admitted.target.backend.set_with_ttl(key, value, ttl).await)
    }

    fn write_epoch(&self) -> Option<CacheWriteEpoch> {
        let admitted = self.target().ok()?;
        let epoch = admitted.target.write_epoch();
        self.admission.ensure_active().ok()?;
        epoch
    }

    async fn set_at_epoch(
        &self,
        epoch: Option<CacheWriteEpoch>,
        key: String,
        value: Vec<u8>,
        ttl: Option<Duration>,
    ) -> CacheResult<()> {
        let admitted = self.target()?;
        let epoch = admitted.target.inner_epoch(epoch).ok_or_else(|| {
            CacheBackendError(
                "cache backend activation changed; reload the source value".to_string(),
            )
        })?;
        self.finish(
            admitted
                .target
                .backend
                .set_at_epoch(Some(epoch), key, value, ttl)
                .await,
        )
    }

    async fn compare_and_set(
        &self,
        key: &str,
        expected: &[u8],
        value: Vec<u8>,
        ttl: Option<Duration>,
    ) -> CacheResult<CacheCompareAndSetOutcome> {
        let admitted = self.target()?;
        self.finish(
            admitted
                .target
                .backend
                .compare_and_set(key, expected, value, ttl)
                .await,
        )
    }

    async fn compare_and_set_at_epoch(
        &self,
        epoch: Option<CacheWriteEpoch>,
        key: &str,
        expected: &[u8],
        value: Vec<u8>,
        ttl: Option<Duration>,
    ) -> CacheResult<CacheCompareAndSetOutcome> {
        let admitted = self.target()?;
        let Some(epoch) = admitted.target.inner_epoch(epoch) else {
            return self.finish(Ok(CacheCompareAndSetOutcome::Mismatch));
        };
        self.finish(
            admitted
                .target
                .backend
                .compare_and_set_at_epoch(Some(epoch), key, expected, value, ttl)
                .await,
        )
    }

    async fn invalidate(&self, key: &str) -> CacheResult<()> {
        let admitted = self.target_with_lease(self.admission.admit_waiting().await?)?;
        self.finish(admitted.target.backend.invalidate(key).await)
    }

    async fn reconcile_local_state(&self) -> CacheResult<()> {
        let admitted = self.target()?;
        self.finish(admitted.target.backend.reconcile_local_state().await)
    }

    fn stats(&self) -> CacheStats {
        self.target().map_or_else(
            |_| CacheStats::default(),
            |admitted| admitted.target.backend.stats(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::Notify;

    struct BlockingRead {
        started: Arc<Notify>,
        release: Arc<Notify>,
    }

    #[async_trait]
    impl CacheBackend for BlockingRead {
        async fn health(&self) -> CacheResult<()> {
            Ok(())
        }

        async fn get(&self, _key: &str) -> CacheResult<Option<Vec<u8>>> {
            self.started.notify_one();
            self.release.notified().await;
            Ok(Some(vec![1]))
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
            Ok(())
        }

        fn stats(&self) -> CacheStats {
            CacheStats::default()
        }
    }

    #[tokio::test]
    async fn retirement_waits_for_admitted_io_and_rejects_its_late_result() {
        let admission = Arc::new(ValueBackendAdmission::default());
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let handle = Arc::new(ManagedValueBackend::new(
            Arc::new(BlockingRead {
                started: started.clone(),
                release: release.clone(),
            }),
            admission.clone(),
        ));
        let worker = handle.clone();
        let read = tokio::spawn(async move { worker.get("key").await });
        started.notified().await;
        admission.retire();
        handle.release_retired_target();
        assert!(handle.health().await.is_err());
        assert!(admission.operations.try_write().is_err());
        release.notify_one();
        admission.wait_retired().await.unwrap();
        assert!(read.await.unwrap().is_err());
    }

    #[tokio::test]
    async fn reversible_quiescence_drains_and_cancel_or_drop_reopens_admission() {
        let admission = Arc::new(ValueBackendAdmission::default());
        let admitted = admission.admit().unwrap();
        let mut pending = Box::pin(admission.quiesce(Duration::from_secs(5)));
        assert!(
            std::future::Future::poll(
                pending.as_mut(),
                &mut std::task::Context::from_waker(std::task::Waker::noop())
            )
            .is_pending()
        );
        assert!(admission.admit().is_err());
        assert!(admission.quiesce(Duration::from_secs(5)).await.is_err());
        drop(pending);
        assert!(admission.admit().is_ok());
        assert!(admission.quiesce(Duration::ZERO).await.is_err());
        assert!(admission.admit().is_ok());
        let mut pending = Box::pin(admission.quiesce(Duration::from_secs(5)));
        assert!(
            std::future::Future::poll(
                pending.as_mut(),
                &mut std::task::Context::from_waker(std::task::Waker::noop())
            )
            .is_pending()
        );
        drop(admitted);
        let barrier = pending.await.unwrap();
        assert!(admission.admit().is_err());
        let mut construction = Box::pin(admission.admit_waiting());
        assert!(
            std::future::Future::poll(
                construction.as_mut(),
                &mut std::task::Context::from_waker(std::task::Waker::noop())
            )
            .is_pending()
        );
        drop(barrier);
        assert!(construction.await.is_ok());
        assert!(admission.admit().is_ok());
    }

    #[tokio::test]
    async fn terminal_retirement_cannot_be_rolled_back_by_quiescence() {
        let admission = Arc::new(ValueBackendAdmission::default());
        let barrier = admission.quiesce(Duration::from_secs(5)).await.unwrap();
        let mut waiting = Box::pin(admission.admit_waiting());
        assert!(
            std::future::Future::poll(
                waiting.as_mut(),
                &mut std::task::Context::from_waker(std::task::Waker::noop())
            )
            .is_pending()
        );
        admission.retire();
        assert!(waiting.await.is_err());
        drop(barrier);
        assert!(admission.admit().is_err());
        assert!(admission.admit_waiting().await.is_err());
        assert!(admission.quiesce(Duration::from_secs(5)).await.is_err());
        admission.wait_retired().await.unwrap();
    }

    #[tokio::test]
    async fn cancelling_an_operation_releases_its_drain_lease() {
        let admission = Arc::new(ValueBackendAdmission::default());
        let started = Arc::new(Notify::new());
        let handle = Arc::new(ManagedValueBackend::new(
            Arc::new(BlockingRead {
                started: started.clone(),
                release: Arc::new(Notify::new()),
            }),
            admission.clone(),
        ));
        let worker = handle.clone();
        let read = tokio::spawn(async move { worker.get("key").await });
        started.notified().await;
        admission.retire();
        assert!(admission.operations.try_write().is_err());
        read.abort();
        assert!(read.await.unwrap_err().is_cancelled());
        admission.wait_retired().await.unwrap();
    }
}
