//! Runtime-owned handles for deployment-selected value caches.
//!
//! The registry owns the handle, not just the concrete backend. Consumers
//! retain the handle while the lifecycle owner controls target admission.
//! No mutex is held across backend I/O.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use async_trait::async_trait;
use rustok_core::context::CacheWriteEpoch;
use rustok_core::{CacheBackend, CacheCompareAndSetOutcome, CacheStats, Error, Result};

pub(crate) const VALUE_BACKENDS_RETIRED: &str = "cache value backend lifecycle is retired";

pub(crate) struct ManagedValueBackend {
    target: Mutex<Option<Arc<dyn CacheBackend>>>,
    retired: Arc<AtomicBool>,
}

impl ManagedValueBackend {
    pub(crate) fn new(
        target: Arc<dyn CacheBackend>,
        retired: Arc<AtomicBool>,
    ) -> Self {
        Self {
            target: Mutex::new(Some(target)),
            retired,
        }
    }

    fn ensure_active(&self) -> Result<()> {
        if self.retired.load(Ordering::Acquire) {
            return Err(Error::Cache(VALUE_BACKENDS_RETIRED.to_string()));
        }
        Ok(())
    }

    fn target(&self) -> Result<Arc<dyn CacheBackend>> {
        self.ensure_active()?;
        let target = self
            .target
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .ok_or_else(|| Error::Cache(VALUE_BACKENDS_RETIRED.to_string()))?;
        // Admission must not succeed if retirement raced with target selection.
        self.ensure_active()?;
        Ok(target)
    }

    fn finish<T>(&self, result: Result<T>) -> Result<T> {
        self.ensure_active()?;
        result
    }

    /// Release the registry's target after the shared admission fence closes.
    /// An operation already admitted can retain its own Arc until it settles.
    pub(crate) fn release_retired_target(&self) {
        debug_assert!(self.retired.load(Ordering::Acquire));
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
    async fn health(&self) -> Result<()> {
        let target = self.target()?;
        self.finish(target.health().await)
    }

    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
        let target = self.target()?;
        self.finish(target.get(key).await)
    }

    async fn set(&self, key: String, value: Vec<u8>) -> Result<()> {
        let target = self.target()?;
        self.finish(target.set(key, value).await)
    }

    async fn set_with_ttl(&self, key: String, value: Vec<u8>, ttl: Duration) -> Result<()> {
        let target = self.target()?;
        self.finish(target.set_with_ttl(key, value, ttl).await)
    }

    fn write_epoch(&self) -> Option<CacheWriteEpoch> {
        let target = self.target().ok()?;
        let epoch = target.write_epoch();
        self.ensure_active().ok()?;
        epoch
    }

    async fn set_at_epoch(
        &self,
        epoch: Option<CacheWriteEpoch>,
        key: String,
        value: Vec<u8>,
        ttl: Option<Duration>,
    ) -> Result<()> {
        let target = self.target()?;
        self.finish(target.set_at_epoch(epoch, key, value, ttl).await)
    }

    async fn compare_and_set(
        &self,
        key: &str,
        expected: &[u8],
        value: Vec<u8>,
        ttl: Option<Duration>,
    ) -> Result<CacheCompareAndSetOutcome> {
        let target = self.target()?;
        self.finish(target.compare_and_set(key, expected, value, ttl).await)
    }

    async fn compare_and_set_at_epoch(
        &self,
        epoch: Option<CacheWriteEpoch>,
        key: &str,
        expected: &[u8],
        value: Vec<u8>,
        ttl: Option<Duration>,
    ) -> Result<CacheCompareAndSetOutcome> {
        let target = self.target()?;
        self.finish(
            target
                .compare_and_set_at_epoch(epoch, key, expected, value, ttl)
                .await,
        )
    }

    async fn invalidate(&self, key: &str) -> Result<()> {
        let target = self.target()?;
        self.finish(target.invalidate(key).await)
    }

    async fn reconcile_local_state(&self) -> Result<()> {
        let target = self.target()?;
        self.finish(target.reconcile_local_state().await)
    }

    fn stats(&self) -> CacheStats {
        self.target().map_or_else(|_| CacheStats::default(), |target| target.stats())
    }
}
