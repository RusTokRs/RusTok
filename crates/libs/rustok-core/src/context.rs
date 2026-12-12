use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use sea_orm::DatabaseConnection;

use crate::cache::CacheStats;
use crate::events::EventTransport;
use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheCompareAndSetOutcome {
    Applied,
    Mismatch,
}

/// Write fence: namespace identity and, for a managed target, its activation.
/// The trust bit distinguishes an isolated boot namespace from trusted zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheWriteEpoch {
    pub generation: u64,
    pub trusted: bool,
    /// Process-local target identity, not a durable namespace revision.
    pub activation: Option<uuid::Uuid>,
}

#[async_trait]
pub trait CacheBackend: Send + Sync {
    async fn health(&self) -> Result<()>;
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>>;
    async fn set(&self, key: String, value: Vec<u8>) -> Result<()>;
    async fn set_with_ttl(&self, key: String, value: Vec<u8>, ttl: Duration) -> Result<()>;

    /// Atomically replace a cache entry only when its current bytes equal `expected`.
    ///
    /// `ttl = None` preserves the backend's default write policy. A zero TTL performs a
    /// conditional invalidation. Backends that cannot provide a real atomic primitive fail
    /// closed rather than emulating compare-and-set with a racy GET followed by SET.
    async fn compare_and_set(
        &self,
        _key: &str,
        _expected: &[u8],
        _value: Vec<u8>,
        _ttl: Option<Duration>,
    ) -> Result<CacheCompareAndSetOutcome> {
        Err(Error::Cache(
            "atomic cache compare-and-set is not supported by this backend".to_string(),
        ))
    }

    /// Snapshot of the namespace used for a later source-derived write.
    /// None denotes a backend without namespace rotation. Wrappers must forward
    /// this token and both fenced operations; tokens belong to the same handle.
    fn write_epoch(&self) -> Option<CacheWriteEpoch> {
        None
    }

    /// Write only within the namespace captured before loading the value.
    /// Rotating backends must bind the physical write to that exact epoch.
    async fn set_at_epoch(
        &self,
        epoch: Option<CacheWriteEpoch>,
        key: String,
        value: Vec<u8>,
        ttl: Option<Duration>,
    ) -> Result<()> {
        if epoch.is_some() || self.write_epoch().is_some() {
            return Err(Error::Cache(
                "cache backend does not support fenced writes".to_string(),
            ));
        }
        match ttl {
            Some(ttl) => self.set_with_ttl(key, value, ttl).await,
            None => self.set(key, value).await,
        }
    }

    /// Compare and set within the namespace of the observed bytes.
    async fn compare_and_set_at_epoch(
        &self,
        epoch: Option<CacheWriteEpoch>,
        key: &str,
        expected: &[u8],
        value: Vec<u8>,
        ttl: Option<Duration>,
    ) -> Result<CacheCompareAndSetOutcome> {
        if epoch.is_some() || self.write_epoch().is_some() {
            return Err(Error::Cache(
                "cache backend does not support fenced CAS".to_string(),
            ));
        }
        self.compare_and_set(key, expected, value, ttl).await
    }

    async fn invalidate(&self, key: &str) -> Result<()>;

    /// Reconcile degradation-aware local state with the shared primary.
    ///
    /// Default: backends without local degraded state have nothing to reconcile. A backend that
    /// fails closed after losing track of a local invalidation (see the cache module's
    /// degradation-aware fallback) implements this to prove primary health and replay retained
    /// work, which is the only sanctioned way out of that state. Callers must only invoke it when
    /// the shared primary has just been confirmed reachable.
    async fn reconcile_local_state(&self) -> Result<()> {
        Ok(())
    }

    fn stats(&self) -> CacheStats;
}

#[async_trait]
pub trait SearchBackend: Send + Sync {
    async fn health(&self) -> Result<()>;
}

pub struct AppContext {
    pub db: Arc<DatabaseConnection>,
    pub events: Arc<dyn EventTransport>,
    pub cache: Arc<dyn CacheBackend>,
    pub search: Arc<dyn SearchBackend>,
}

impl AppContext {
    pub async fn new(
        db: DatabaseConnection,
        events: Arc<dyn EventTransport>,
        cache: Arc<dyn CacheBackend>,
        search: Arc<dyn SearchBackend>,
    ) -> Result<Self> {
        let db = Arc::new(db);

        Ok(Self {
            db,
            events,
            cache,
            search,
        })
    }
}
