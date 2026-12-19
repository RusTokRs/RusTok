use std::any::Any;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, OnceLock, Weak};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::CacheService;
use crate::backend_target::ResolvedCacheTarget;

const GENERATION_KEY_PREFIX: &str = "rustok:cache-generation:v1";
const DEFAULT_GENERATION_OPERATION_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_GENERATION_NAMESPACE_BYTES: usize = 512;
/// Advance the shared counter to a trusted local observation, never lowering it.
#[cfg(feature = "redis-cache")]
const GENERATION_CATCH_UP_SCRIPT: &str = r#"
-- Lua numbers cannot represent all signed 64-bit integers exactly.
local maximum = '9223372036854775807'
local function valid(value)
    return (value == '0' or string.match(value, '^[1-9][0-9]*$') ~= nil)
        and (#value < #maximum or (#value == #maximum and value <= maximum))
end
local current = redis.call('GET', KEYS[1]) or '0'
local target = ARGV[1]
if not valid(current) or not valid(target) then
    return redis.error_reply('ERR invalid cache generation counter')
end
if #current < #target or (#current == #target and current < target) then
    redis.call('SET', KEYS[1], target)
    return target
end
return current
"#;
pub const DEFAULT_MAX_LOCAL_GENERATION_SNAPSHOTS: usize = 65_536;
pub const DEFAULT_MAX_SHARED_GENERATION_STORES: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheNamespaceGeneration {
    value: u64,
    source: CacheGenerationSource,
}

impl CacheNamespaceGeneration {
    pub fn value(self) -> u64 {
        self.value
    }

    pub fn source(self) -> CacheGenerationSource {
        self.source
    }

    pub fn is_shared(self) -> bool {
        self.source == CacheGenerationSource::SharedRedis
    }

    /// Canonical component that can be appended to a versioned cache key.
    pub fn key_component(self) -> String {
        format!("g-{}", self.value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheGenerationSource {
    SharedRedis,
    LocalOnly,
    LocalFallback,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheGenerationStats {
    pub shared_reads: u64,
    pub shared_bumps: u64,
    pub read_failures: u64,
    pub bump_failures: u64,
    pub local_fallback_reads: u64,
    /// Regression detections that were healed by writing the local observation back to Redis.
    pub shared_catch_up_writes: u64,
    /// Regression detections that could not be healed; the namespace is still divergent.
    pub shared_catch_up_failures: u64,
}

#[derive(Default)]
struct CacheGenerationMetrics {
    shared_reads: AtomicU64,
    shared_bumps: AtomicU64,
    read_failures: AtomicU64,
    bump_failures: AtomicU64,
    local_fallback_reads: AtomicU64,
    shared_catch_up_writes: AtomicU64,
    shared_catch_up_failures: AtomicU64,
}

/// Shared namespace generation store.
///
/// Cache keys can include `CacheNamespaceGeneration::key_component()`. Bumping the generation
/// makes every value from the previous namespace generation unreachable without scanning or
/// deleting Redis keys. When Redis is configured, a failed bump is returned as an error because
/// acknowledging a process-local bump would not invalidate other instances.
///
/// Generation snapshots are monotonic. A Redis value lower than the process-local observation is
/// treated as shared state loss, and a Redis read failure can fall back only when this process has
/// previously observed or explicitly seeded a generation for the namespace. Trusted snapshots are
/// intentionally not evicted because eviction would silently discard fallback state; instead the
/// store rejects new namespaces after a bounded capacity is reached.
#[derive(Clone)]
pub struct CacheNamespaceGenerationStore {
    target: Arc<ResolvedCacheTarget>,
    local: Arc<StdMutex<HashMap<String, u64>>>,
    max_local_snapshots: usize,
    operation_timeout: Duration,
    metrics: Arc<CacheGenerationMetrics>,
    registry_rejected: bool,
}

impl CacheNamespaceGenerationStore {
    fn new(target: Arc<ResolvedCacheTarget>) -> Self {
        Self {
            target,
            local: Arc::new(StdMutex::new(HashMap::new())),
            max_local_snapshots: DEFAULT_MAX_LOCAL_GENERATION_SNAPSHOTS,
            operation_timeout: DEFAULT_GENERATION_OPERATION_TIMEOUT,
            metrics: Arc::new(CacheGenerationMetrics::default()),
            registry_rejected: false,
        }
    }

    fn reject_registry_capacity(mut self) -> Self {
        self.registry_rejected = true;
        self
    }

    fn ensure_registry_available(&self) -> Result<(), CacheGenerationError> {
        if self.registry_rejected {
            Err(
                CacheGenerationError::GenerationStoreRegistryCapacityExceeded {
                    maximum: DEFAULT_MAX_SHARED_GENERATION_STORES,
                },
            )
        } else {
            Ok(())
        }
    }

    pub fn with_operation_timeout(
        mut self,
        operation_timeout: Duration,
    ) -> Result<Self, CacheGenerationError> {
        if operation_timeout.is_zero() {
            return Err(CacheGenerationError::ZeroOperationTimeout);
        }
        self.operation_timeout = operation_timeout;
        Ok(self)
    }

    /// Set a hard bound for trusted local namespace snapshots.
    ///
    /// Existing namespaces may continue to advance after the limit is reached. A previously unseen
    /// namespace is rejected instead of evicting trusted state and weakening outage recovery.
    pub fn with_max_local_snapshots(
        mut self,
        max_local_snapshots: usize,
    ) -> Result<Self, CacheGenerationError> {
        if max_local_snapshots == 0 {
            return Err(CacheGenerationError::ZeroLocalSnapshotCapacity);
        }
        let current = self.local_snapshot_count();
        if current > max_local_snapshots {
            return Err(CacheGenerationError::LocalSnapshotCapacityExceeded {
                count: current,
                maximum: max_local_snapshots,
            });
        }
        self.max_local_snapshots = max_local_snapshots;
        Ok(self)
    }

    /// A correctness-sensitive Redis recovery must not acknowledge a local
    /// fallback as shared authority. Reuses the normal store's bounded
    /// read/catch-up path but rejects every non-shared result.
    pub async fn read_verified_shared(
        &self,
        namespace: &str,
    ) -> Result<CacheNamespaceGeneration, CacheGenerationError> {
        if !self.target.redis_required() {
            return Err(CacheGenerationError::Redis(
                "shared generation verification requires Redis".into(),
            ));
        }
        let generation = self.read(namespace).await?;
        if !generation.is_shared() {
            return Err(CacheGenerationError::Redis(
                "shared generation was not verified; local fallback is not authority".into(),
            ));
        }
        Ok(generation)
    }

    pub async fn read(
        &self,
        namespace: &str,
    ) -> Result<CacheNamespaceGeneration, CacheGenerationError> {
        if let Err(error) = self.ensure_registry_available() {
            self.metrics.read_failures.fetch_add(1, Ordering::Relaxed);
            return Err(error);
        }
        let namespace_key = generation_key(namespace)?;

        #[cfg(feature = "redis-cache")]
        if let Some(client) = &self.target.redis_client {
            match self.read_shared(client, &namespace_key).await {
                Ok(value) => match self.observe_shared(&namespace_key, value) {
                    Ok(()) => {
                        self.metrics.shared_reads.fetch_add(1, Ordering::Relaxed);
                        return Ok(CacheNamespaceGeneration {
                            value,
                            source: CacheGenerationSource::SharedRedis,
                        });
                    }
                    Err(CacheGenerationError::GenerationRegressed { local, shared }) => {
                        // A shared value below a trusted local observation means the shared counter
                        // was lost (for example a Redis restart without persistence). Serving only
                        // the local value leaves the fleet in different key spaces, so write the
                        // trusted observation back and converge on it when Redis accepts the write.
                        match self.catch_up_shared(client, &namespace_key, local).await {
                            Ok(healed) => {
                                self.metrics
                                    .shared_catch_up_writes
                                    .fetch_add(1, Ordering::Relaxed);
                                // A concurrent observation can advance the local floor while
                                // the script is in flight. Never certify an older result.
                                if let Err(error) = self.observe_shared(&namespace_key, healed) {
                                    self.metrics.read_failures.fetch_add(1, Ordering::Relaxed);
                                    return Err(error);
                                }
                                self.metrics.shared_reads.fetch_add(1, Ordering::Relaxed);
                                tracing::warn!(
                                    namespace,
                                    local,
                                    shared,
                                    generation = healed,
                                    "Shared cache generation regressed; restored it from the trusted local observation"
                                );
                                return Ok(CacheNamespaceGeneration {
                                    value: healed,
                                    source: CacheGenerationSource::SharedRedis,
                                });
                            }
                            Err(error) => {
                                self.metrics
                                    .shared_catch_up_failures
                                    .fetch_add(1, Ordering::Relaxed);
                                self.metrics
                                    .local_fallback_reads
                                    .fetch_add(1, Ordering::Relaxed);
                                tracing::warn!(
                                    %error,
                                    namespace,
                                    local,
                                    shared,
                                    "Shared cache generation regressed and could not be restored; this namespace stays divergent until Redis recovers"
                                );
                                return Ok(CacheNamespaceGeneration {
                                    value: self.local_snapshot(&namespace_key).unwrap_or(local),
                                    source: CacheGenerationSource::LocalFallback,
                                });
                            }
                        }
                    }
                    Err(CacheGenerationError::LocalSnapshotCapacityExceeded { .. }) => {
                        self.metrics.shared_reads.fetch_add(1, Ordering::Relaxed);
                        return Ok(CacheNamespaceGeneration {
                            value,
                            source: CacheGenerationSource::SharedRedis,
                        });
                    }
                    Err(error) => {
                        self.metrics.read_failures.fetch_add(1, Ordering::Relaxed);
                        return Err(error);
                    }
                },
                Err(error) => {
                    self.metrics.read_failures.fetch_add(1, Ordering::Relaxed);
                    let Some(value) = self.local_snapshot(&namespace_key) else {
                        tracing::warn!(
                            %error,
                            namespace,
                            "Shared cache generation read failed without a trusted local snapshot"
                        );
                        return Err(CacheGenerationError::NoLocalSnapshot);
                    };
                    self.metrics
                        .local_fallback_reads
                        .fetch_add(1, Ordering::Relaxed);
                    tracing::warn!(
                        %error,
                        namespace,
                        generation = value,
                        "Shared cache generation read failed; using last observed local snapshot"
                    );
                    return Ok(CacheNamespaceGeneration {
                        value,
                        source: CacheGenerationSource::LocalFallback,
                    });
                }
            }
        }

        if self.target.redis_required() {
            self.metrics.read_failures.fetch_add(1, Ordering::Relaxed);
            return Err(CacheGenerationError::Redis(
                "Redis generation client unavailable".to_string(),
            ));
        }

        Ok(CacheNamespaceGeneration {
            value: self.local_snapshot(&namespace_key).unwrap_or(0),
            source: CacheGenerationSource::LocalOnly,
        })
    }

    pub async fn bump(
        &self,
        namespace: &str,
    ) -> Result<CacheNamespaceGeneration, CacheGenerationError> {
        if let Err(error) = self.ensure_registry_available() {
            self.metrics.bump_failures.fetch_add(1, Ordering::Relaxed);
            return Err(error);
        }
        let namespace_key = generation_key(namespace)?;

        #[cfg(feature = "redis-cache")]
        if let Some(client) = &self.target.redis_client {
            match self.bump_shared(client, &namespace_key).await {
                Ok(value) => {
                    if let Err(error) = self.observe_shared(&namespace_key, value) {
                        self.metrics.bump_failures.fetch_add(1, Ordering::Relaxed);
                        // The shared counter already moved: report it distinctly so a caller does
                        // not retry the bump and rotate the namespace a second time.
                        return Err(CacheGenerationError::SharedBumpAppliedLocalLag {
                            generation: value,
                            detail: error.to_string(),
                        });
                    }
                    self.metrics.shared_bumps.fetch_add(1, Ordering::Relaxed);
                    return Ok(CacheNamespaceGeneration {
                        value,
                        source: CacheGenerationSource::SharedRedis,
                    });
                }
                Err(error) => {
                    self.metrics.bump_failures.fetch_add(1, Ordering::Relaxed);
                    return Err(error);
                }
            }
        }

        if self.target.redis_required() {
            self.metrics.bump_failures.fetch_add(1, Ordering::Relaxed);
            return Err(CacheGenerationError::Redis(
                "Redis generation client unavailable".to_string(),
            ));
        }

        let value = {
            let mut local = self
                .local
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            self.ensure_snapshot_capacity(&local, &namespace_key)?;
            let value = local.entry(namespace_key).or_insert(0);
            *value = value
                .checked_add(1)
                .ok_or(CacheGenerationError::GenerationOverflow)?;
            *value
        };
        Ok(CacheNamespaceGeneration {
            value,
            source: CacheGenerationSource::LocalOnly,
        })
    }

    /// Seed a generation restored from a durable consumer checkpoint.
    ///
    /// A seed can advance or repeat the current snapshot, but it can never lower it.
    pub fn seed_local(&self, namespace: &str, generation: u64) -> Result<(), CacheGenerationError> {
        self.ensure_registry_available()?;
        let namespace_key = generation_key(namespace)?;
        self.observe_shared(&namespace_key, generation)
    }

    pub fn stats(&self) -> CacheGenerationStats {
        CacheGenerationStats {
            shared_reads: self.metrics.shared_reads.load(Ordering::Relaxed),
            shared_bumps: self.metrics.shared_bumps.load(Ordering::Relaxed),
            read_failures: self.metrics.read_failures.load(Ordering::Relaxed),
            bump_failures: self.metrics.bump_failures.load(Ordering::Relaxed),
            local_fallback_reads: self.metrics.local_fallback_reads.load(Ordering::Relaxed),
            shared_catch_up_writes: self.metrics.shared_catch_up_writes.load(Ordering::Relaxed),
            shared_catch_up_failures: self
                .metrics
                .shared_catch_up_failures
                .load(Ordering::Relaxed),
        }
    }

    pub fn local_snapshot_count(&self) -> usize {
        self.local
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    pub fn max_local_snapshots(&self) -> usize {
        self.max_local_snapshots
    }

    fn local_snapshot(&self, namespace_key: &str) -> Option<u64> {
        self.local
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(namespace_key)
            .copied()
    }

    fn observe_shared(
        &self,
        namespace_key: &str,
        generation: u64,
    ) -> Result<(), CacheGenerationError> {
        let mut local = self
            .local
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(previous) = local.get(namespace_key).copied() {
            if generation < previous {
                return Err(CacheGenerationError::GenerationRegressed {
                    local: previous,
                    shared: generation,
                });
            }
        } else {
            self.ensure_snapshot_capacity(&local, namespace_key)?;
        }
        local.insert(namespace_key.to_string(), generation);
        Ok(())
    }

    fn ensure_snapshot_capacity(
        &self,
        local: &HashMap<String, u64>,
        namespace_key: &str,
    ) -> Result<(), CacheGenerationError> {
        if local.contains_key(namespace_key) {
            return Ok(());
        }
        let next_count = local.len().saturating_add(1);
        if next_count > self.max_local_snapshots {
            return Err(CacheGenerationError::LocalSnapshotCapacityExceeded {
                count: next_count,
                maximum: self.max_local_snapshots,
            });
        }
        Ok(())
    }

    #[cfg(feature = "redis-cache")]
    async fn read_shared(
        &self,
        client: &redis::Client,
        key: &str,
    ) -> Result<u64, CacheGenerationError> {
        let mut connection = generation_timeout(
            self.operation_timeout,
            "generation connection",
            client.get_multiplexed_async_connection(),
        )
        .await?;
        let value = generation_timeout(
            self.operation_timeout,
            "generation GET",
            redis::cmd("GET")
                .arg(key)
                .query_async::<Option<String>>(&mut connection),
        )
        .await?;
        value
            .as_deref()
            .map(parse_redis_generation)
            .transpose()
            .map(|value| value.unwrap_or(0))
    }

    /// Restore a lost shared counter from this process's trusted local observation.
    ///
    /// The comparison and the write happen in one script so a concurrent bump cannot be rolled
    /// back: the script only advances the counter, never lowers it.
    #[cfg(feature = "redis-cache")]
    async fn catch_up_shared(
        &self,
        client: &redis::Client,
        key: &str,
        trusted_generation: u64,
    ) -> Result<u64, CacheGenerationError> {
        let mut connection = generation_timeout(
            self.operation_timeout,
            "generation connection",
            client.get_multiplexed_async_connection(),
        )
        .await?;
        let healed = generation_timeout(
            self.operation_timeout,
            "generation catch-up",
            redis::Script::new(GENERATION_CATCH_UP_SCRIPT)
                .key(key)
                .arg(trusted_generation.to_string())
                .invoke_async::<String>(&mut connection),
        )
        .await?;
        parse_redis_generation(&healed)
    }

    #[cfg(feature = "redis-cache")]
    async fn bump_shared(
        &self,
        client: &redis::Client,
        key: &str,
    ) -> Result<u64, CacheGenerationError> {
        let mut connection = generation_timeout(
            self.operation_timeout,
            "generation connection",
            client.get_multiplexed_async_connection(),
        )
        .await?;
        generation_timeout(
            self.operation_timeout,
            "generation INCR",
            redis::cmd("INCR")
                .arg(key)
                .query_async::<u64>(&mut connection),
        )
        .await
    }
}

struct RegisteredGenerationStore {
    identity: Weak<dyn Any + Send + Sync>,
    store: CacheNamespaceGenerationStore,
}

type GenerationStoreRegistry = HashMap<usize, RegisteredGenerationStore>;

fn generation_store_registry() -> &'static StdMutex<GenerationStoreRegistry> {
    static REGISTRY: OnceLock<StdMutex<GenerationStoreRegistry>> = OnceLock::new();
    REGISTRY.get_or_init(|| StdMutex::new(HashMap::new()))
}

fn generation_store_identity_key(identity: &Arc<dyn Any + Send + Sync>) -> usize {
    Arc::as_ptr(identity) as *const () as usize
}

fn registered_store_for_identity(
    registry: &GenerationStoreRegistry,
    identity_key: usize,
    identity: &Arc<dyn Any + Send + Sync>,
) -> Option<CacheNamespaceGenerationStore> {
    let registered = registry.get(&identity_key)?;
    let registered_identity = registered.identity.upgrade()?;
    if Arc::ptr_eq(&registered_identity, identity) {
        Some(registered.store.clone())
    } else {
        None
    }
}

fn prune_dead_generation_stores(registry: &mut GenerationStoreRegistry) {
    registry.retain(|_, registered| registered.identity.strong_count() > 0);
}

impl CacheService {
    pub fn namespace_generations(&self) -> CacheNamespaceGenerationStore {
        let identity = self.generation_store_identity();
        let identity_key = generation_store_identity_key(&identity);
        let mut registry = generation_store_registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        prune_dead_generation_stores(&mut registry);
        if let Some(store) = registered_store_for_identity(&registry, identity_key, &identity) {
            return store;
        }
        // A pointer key may only alias a stale/dead allocation. Remove it before inserting a new
        // identity so allocator address reuse can never attach a service to another store.
        registry.remove(&identity_key);

        let store = CacheNamespaceGenerationStore::new(Arc::clone(self.resolved_target()));

        if registry.len() >= DEFAULT_MAX_SHARED_GENERATION_STORES {
            tracing::error!(
                maximum = DEFAULT_MAX_SHARED_GENERATION_STORES,
                "Cache generation store registry is full; returning a fail-closed store"
            );
            return store.reject_registry_capacity();
        }

        registry.insert(
            identity_key,
            RegisteredGenerationStore {
                identity: Arc::downgrade(&identity),
                store: store.clone(),
            },
        );
        store
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CacheGenerationError {
    EmptyNamespace,
    NamespaceTooLarge {
        length: usize,
        maximum: usize,
    },
    ZeroOperationTimeout,
    ZeroLocalSnapshotCapacity,
    LocalSnapshotCapacityExceeded {
        count: usize,
        maximum: usize,
    },
    GenerationStoreRegistryCapacityExceeded {
        maximum: usize,
    },
    GenerationOverflow,
    NoLocalSnapshot,
    GenerationRegressed {
        local: u64,
        shared: u64,
    },
    /// The shared counter was advanced but this process could not record the new value.
    ///
    /// The increment is already durable in Redis and visible to the fleet, so retrying the bump
    /// would rotate the namespace twice. The caller must re-`read()` the generation instead.
    SharedBumpAppliedLocalLag {
        generation: u64,
        detail: String,
    },
    Redis(String),
    Timeout {
        operation: &'static str,
        timeout_ms: u128,
    },
}

impl std::fmt::Display for CacheGenerationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyNamespace => {
                write!(formatter, "cache generation namespace must not be empty")
            }
            Self::NamespaceTooLarge { length, maximum } => write!(
                formatter,
                "cache generation namespace is {length} bytes; maximum is {maximum}"
            ),
            Self::ZeroOperationTimeout => {
                write!(
                    formatter,
                    "cache generation operation timeout must be greater than zero"
                )
            }
            Self::ZeroLocalSnapshotCapacity => {
                write!(
                    formatter,
                    "cache generation local snapshot capacity must be greater than zero"
                )
            }
            Self::LocalSnapshotCapacityExceeded { count, maximum } => write!(
                formatter,
                "cache generation local snapshot count {count} exceeds maximum {maximum}"
            ),
            Self::GenerationStoreRegistryCapacityExceeded { maximum } => write!(
                formatter,
                "cache generation store registry reached capacity {maximum}"
            ),
            Self::GenerationOverflow => write!(formatter, "cache generation counter overflowed"),
            Self::NoLocalSnapshot => write!(
                formatter,
                "shared cache generation is unavailable and no trusted local snapshot exists"
            ),
            Self::GenerationRegressed { local, shared } => write!(
                formatter,
                "shared cache generation regressed from local {local} to {shared}"
            ),
            Self::SharedBumpAppliedLocalLag { generation, detail } => write!(
                formatter,
                "shared cache generation advanced to {generation} but the local snapshot was not \
                 updated ({detail}); re-read the generation instead of bumping again"
            ),
            Self::Redis(message) => write!(formatter, "cache generation Redis error: {message}"),
            Self::Timeout {
                operation,
                timeout_ms,
            } => write!(
                formatter,
                "cache {operation} timed out after {timeout_ms} ms"
            ),
        }
    }
}

impl std::error::Error for CacheGenerationError {}

fn generation_key(namespace: &str) -> Result<String, CacheGenerationError> {
    let namespace = namespace.trim();
    if namespace.is_empty() {
        return Err(CacheGenerationError::EmptyNamespace);
    }
    if namespace.len() > MAX_GENERATION_NAMESPACE_BYTES {
        return Err(CacheGenerationError::NamespaceTooLarge {
            length: namespace.len(),
            maximum: MAX_GENERATION_NAMESPACE_BYTES,
        });
    }
    Ok(format!(
        "{GENERATION_KEY_PREFIX}:{}",
        hex::encode(Sha256::digest(namespace.as_bytes()))
    ))
}

/// Candidate inspection uses the canonical key but never the recovering
/// store: a read must not register observations, repair or advance a counter.
#[cfg(feature = "redis-cache")]
pub(crate) async fn read_candidate_generation(
    client: &redis::Client,
    namespace: &str,
) -> rustok_core::Result<Option<u64>> {
    use rustok_core::Error;
    let key = generation_key(namespace)
        .map_err(|_| Error::Cache("invalid candidate generation namespace".into()))?;
    let mut connection = generation_timeout(
        DEFAULT_GENERATION_OPERATION_TIMEOUT,
        "candidate generation connection",
        client.get_multiplexed_async_connection(),
    )
    .await
    .map_err(|_| Error::Cache("candidate generation connection failed".into()))?;
    let value = generation_timeout(
        DEFAULT_GENERATION_OPERATION_TIMEOUT,
        "candidate generation GET",
        redis::cmd("GET")
            .arg(key)
            .query_async::<Option<String>>(&mut connection),
    )
    .await
    .map_err(|_| Error::Cache("candidate generation read failed".into()))?;
    parse_candidate_generation(value.as_deref())
}

#[cfg(feature = "redis-cache")]
fn parse_redis_generation(value: &str) -> Result<u64, CacheGenerationError> {
    value
        .parse::<u64>()
        .ok()
        .filter(|number| *number <= i64::MAX as u64 && number.to_string() == value)
        .ok_or_else(|| CacheGenerationError::Redis("invalid cache generation counter".into()))
}

#[cfg(feature = "redis-cache")]
fn parse_candidate_generation(value: Option<&str>) -> rustok_core::Result<Option<u64>> {
    let Some(value) = value else { return Ok(None) };
    let parsed = parse_redis_generation(value)
        .ok()
        .filter(|number| *number < i64::MAX as u64)
        .ok_or_else(|| {
            rustok_core::Error::Cache("candidate generation is malformed or exhausted".into())
        })?;
    Ok(Some(parsed))
}

#[cfg(all(test, feature = "redis-cache"))]
#[test]
fn candidate_generation_distinguishes_missing_zero_and_invalid_values() {
    assert_eq!(parse_candidate_generation(None).unwrap(), None);
    assert_eq!(parse_candidate_generation(Some("0")).unwrap(), Some(0));
    assert_eq!(parse_candidate_generation(Some("12")).unwrap(), Some(12));
    for invalid in [
        "-1",
        "+1",
        "01",
        "1.5",
        "9223372036854775807",
        "18446744073709551616",
    ] {
        assert!(parse_candidate_generation(Some(invalid)).is_err());
    }
}

#[cfg(feature = "redis-cache")]
async fn generation_timeout<T, F, E>(
    timeout: Duration,
    operation: &'static str,
    future: F,
) -> Result<T, CacheGenerationError>
where
    F: std::future::Future<Output = Result<T, E>>,
    E: std::fmt::Display,
{
    tokio::time::timeout(timeout, future)
        .await
        .map_err(|_| CacheGenerationError::Timeout {
            operation,
            timeout_ms: timeout.as_millis(),
        })?
        .map_err(|error| CacheGenerationError::Redis(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn local_generation_starts_at_zero_and_bumps_monotonically() {
        let service = CacheService::from_url(None);
        let generations = service.namespace_generations();

        let initial = generations.read("tenant-cache").await.unwrap();
        assert_eq!(initial.value(), 0);
        assert_eq!(initial.source(), CacheGenerationSource::LocalOnly);

        let first = generations.bump("tenant-cache").await.unwrap();
        let second = generations.bump("tenant-cache").await.unwrap();
        assert_eq!(first.value(), 1);
        assert_eq!(second.value(), 2);
        assert_eq!(second.key_component(), "g-2");
        assert_eq!(generations.read("tenant-cache").await.unwrap().value(), 2);
    }

    #[tokio::test]
    async fn service_handles_share_generation_snapshots_without_cross_service_aliasing() {
        let first_service = CacheService::from_mode(crate::CacheDeploymentMode::Memory, None);
        let first_handle = first_service.namespace_generations();
        first_handle.seed_local("shared-handle", 9).unwrap();

        assert_eq!(
            first_service
                .clone()
                .namespace_generations()
                .read("shared-handle")
                .await
                .unwrap()
                .value(),
            9
        );

        let second_service = CacheService::from_mode(crate::CacheDeploymentMode::Memory, None);
        assert_eq!(
            second_service
                .namespace_generations()
                .read("shared-handle")
                .await
                .unwrap()
                .value(),
            0
        );
    }

    #[tokio::test]
    async fn unavailable_required_redis_never_creates_a_local_generation_authority() {
        let service =
            CacheService::from_mode(crate::CacheDeploymentMode::Redis, Some("://invalid-target"));
        let generations = service.namespace_generations();
        assert!(matches!(
            generations.read("required").await,
            Err(CacheGenerationError::Redis(_))
        ));
        assert!(matches!(
            generations.bump("required").await,
            Err(CacheGenerationError::Redis(_))
        ));
        assert_eq!(generations.local_snapshot_count(), 0);
    }

    #[test]
    fn generation_store_registry_reclaims_dead_identities_without_aliasing() {
        let first_identity: Arc<dyn Any + Send + Sync> = Arc::new(String::from("first"));
        let second_identity: Arc<dyn Any + Send + Sync> = Arc::new(String::from("second"));
        let identity_key = generation_store_identity_key(&second_identity);
        let store = CacheNamespaceGenerationStore::new(Arc::new(ResolvedCacheTarget::new(
            crate::CacheDeploymentMode::Memory,
            None,
        )));
        let mut registry = GenerationStoreRegistry::new();
        registry.insert(
            identity_key,
            RegisteredGenerationStore {
                identity: Arc::downgrade(&first_identity),
                store,
            },
        );

        assert!(registered_store_for_identity(&registry, identity_key, &second_identity).is_none());
        assert_eq!(registry.len(), 1);

        drop(first_identity);
        prune_dead_generation_stores(&mut registry);
        assert!(registry.is_empty());
    }

    #[tokio::test]
    async fn generation_store_registry_saturation_fails_closed() {
        let store = CacheNamespaceGenerationStore::new(Arc::new(ResolvedCacheTarget::new(
            crate::CacheDeploymentMode::Memory,
            None,
        )));
        let store = store.reject_registry_capacity();
        let expected = CacheGenerationError::GenerationStoreRegistryCapacityExceeded {
            maximum: DEFAULT_MAX_SHARED_GENERATION_STORES,
        };

        assert_eq!(store.read("tenant-a").await.unwrap_err(), expected);
        assert_eq!(store.bump("tenant-a").await.unwrap_err(), expected);
        assert_eq!(store.seed_local("tenant-a", 1).unwrap_err(), expected);
        assert_eq!(store.local_snapshot_count(), 0);
        assert_eq!(store.stats().read_failures, 1);
        assert_eq!(store.stats().bump_failures, 1);
    }

    #[test]
    fn generation_namespace_is_validated_and_hashed() {
        let first = generation_key("tenant:catalog:v1").unwrap();
        let second = generation_key("tenant:catalog:v1").unwrap();
        assert_eq!(first, second);
        assert!(first.starts_with(GENERATION_KEY_PREFIX));
        assert!(!first.contains("tenant:catalog:v1"));
        assert_eq!(
            generation_key("  ").unwrap_err(),
            CacheGenerationError::EmptyNamespace
        );
    }

    #[test]
    fn rejects_zero_operation_timeout() {
        let service = CacheService::from_url(None);
        let error = service
            .namespace_generations()
            .with_operation_timeout(Duration::ZERO)
            .err()
            .expect("zero timeout must be rejected");
        assert_eq!(error, CacheGenerationError::ZeroOperationTimeout);
    }

    #[test]
    fn rejects_zero_local_snapshot_capacity() {
        let service = CacheService::from_url(None);
        let error = service
            .namespace_generations()
            .with_max_local_snapshots(0)
            .err()
            .expect("zero snapshot capacity must be rejected");
        assert_eq!(error, CacheGenerationError::ZeroLocalSnapshotCapacity);
    }

    #[test]
    fn trusted_local_snapshots_are_bounded_without_evicting_existing_namespaces() {
        let service = CacheService::from_url(None);
        let generations = service
            .namespace_generations()
            .with_max_local_snapshots(2)
            .unwrap();

        generations.seed_local("tenant-a", 1).unwrap();
        generations.seed_local("tenant-b", 2).unwrap();
        generations.seed_local("tenant-a", 3).unwrap();

        assert_eq!(generations.local_snapshot_count(), 2);
        assert_eq!(generations.max_local_snapshots(), 2);
        assert_eq!(
            generations.seed_local("tenant-c", 1).unwrap_err(),
            CacheGenerationError::LocalSnapshotCapacityExceeded {
                count: 3,
                maximum: 2,
            }
        );
        let tenant_a = generation_key("tenant-a").unwrap();
        let tenant_b = generation_key("tenant-b").unwrap();
        assert_eq!(generations.local_snapshot(&tenant_a), Some(3));
        assert_eq!(generations.local_snapshot(&tenant_b), Some(2));
    }

    #[tokio::test]
    async fn local_bump_rejects_new_namespace_after_snapshot_capacity_is_reached() {
        let service = CacheService::from_url(None);
        let generations = service
            .namespace_generations()
            .with_max_local_snapshots(1)
            .unwrap();

        generations.bump("tenant-a").await.unwrap();
        assert_eq!(
            generations.bump("tenant-b").await.unwrap_err(),
            CacheGenerationError::LocalSnapshotCapacityExceeded {
                count: 2,
                maximum: 1,
            }
        );
        assert_eq!(generations.bump("tenant-a").await.unwrap().value(), 2);
    }

    #[test]
    fn durable_seed_and_shared_observation_cannot_regress() {
        let service = CacheService::from_url(None);
        let generations = service.namespace_generations();
        generations.seed_local("tenant-cache", 7).unwrap();
        generations.seed_local("tenant-cache", 7).unwrap();

        assert_eq!(
            generations.seed_local("tenant-cache", 6).unwrap_err(),
            CacheGenerationError::GenerationRegressed {
                local: 7,
                shared: 6,
            }
        );
        let key = generation_key("tenant-cache").unwrap();
        assert_eq!(generations.local_snapshot(&key), Some(7));
    }

    #[tokio::test]
    async fn generation_store_clones_share_the_resolved_target_and_observations() {
        let service = CacheService::from_mode(crate::CacheDeploymentMode::Memory, None);
        let store = service.namespace_generations();
        let retained = service.clone().namespace_generations();
        assert!(Arc::ptr_eq(service.resolved_target(), &store.target));
        assert!(Arc::ptr_eq(&store.target, &retained.target));
        store.seed_local("target-identity", 3).unwrap();
        assert_eq!(retained.read("target-identity").await.unwrap().value(), 3);

        let other = CacheService::from_mode(crate::CacheDeploymentMode::Memory, None);
        let other_store = other.namespace_generations();
        assert!(!Arc::ptr_eq(&store.target, &other_store.target));
        assert_eq!(
            other_store.read("target-identity").await.unwrap().value(),
            0
        );
    }

    #[tokio::test]
    async fn verified_shared_read_rejects_memory_authority() {
        let service = CacheService::from_mode(crate::CacheDeploymentMode::Memory, None);
        let store = service.namespace_generations();
        store.seed_local("verified-shared-memory", 7).unwrap();
        assert_eq!(
            store.read("verified-shared-memory").await.unwrap().value(),
            7
        );
        assert!(
            store
                .read_verified_shared("verified-shared-memory")
                .await
                .is_err()
        );
    }

    #[test]
    fn unknown_namespace_has_no_trusted_fallback_snapshot() {
        let service = CacheService::from_url(None);
        let generations = service.namespace_generations();
        let key = generation_key("never-observed").unwrap();

        assert_eq!(generations.local_snapshot(&key), None);
    }

    #[test]
    fn applied_bump_with_a_stale_local_snapshot_is_reported_distinctly() {
        let error = CacheGenerationError::SharedBumpAppliedLocalLag {
            generation: 12,
            detail: "local snapshot capacity exceeded".to_string(),
        };
        let rendered = error.to_string();
        assert!(rendered.contains("advanced to 12"), "{rendered}");
        assert!(
            rendered.contains("re-read the generation instead of bumping again"),
            "the message must prevent a double rotation: {rendered}"
        );
    }

    #[cfg(feature = "redis-cache")]
    #[test]
    fn redis_generation_parser_preserves_exact_signed_integer_range() {
        for value in [0, 9_007_199_254_740_993, i64::MAX as u64] {
            assert_eq!(parse_redis_generation(&value.to_string()).unwrap(), value);
        }
        for invalid in ["-1", "+1", "01", "1.5", "1e3", "9223372036854775808"] {
            assert!(parse_redis_generation(invalid).is_err());
        }
    }

    #[cfg(feature = "redis-cache")]
    #[tokio::test]
    #[ignore = "requires an isolated Redis instance via RUSTOK_CACHE_REAL_REDIS_URL"]
    async fn redis_generation_catch_up_preserves_precision_and_never_rewinds() {
        let url = std::env::var("RUSTOK_CACHE_REAL_REDIS_URL").unwrap();
        let service = CacheService::from_mode(crate::CacheDeploymentMode::Redis, Some(&url));
        let store = service.namespace_generations();
        let client = service.redis_client().unwrap();
        let namespace = format!("catch-up-regression-{}", uuid::Uuid::new_v4());
        let key = generation_key(&namespace).unwrap();
        let mut connection = client.get_multiplexed_async_connection().await.unwrap();
        let floor = 9_007_199_254_740_993_u64;
        store.seed_local(&namespace, floor).unwrap();
        let healed = store.read_verified_shared(&namespace).await.unwrap();
        let stored: String = redis::cmd("GET")
            .arg(&key)
            .query_async(&mut connection)
            .await
            .unwrap();
        assert_eq!(healed.value(), floor);
        assert_eq!(stored, floor.to_string());
        let newer = i64::MAX as u64 - 1;
        redis::cmd("SET")
            .arg(&key)
            .arg(newer.to_string())
            .query_async::<()>(&mut connection)
            .await
            .unwrap();
        assert_eq!(
            store.catch_up_shared(client, &key, floor).await.unwrap(),
            newer
        );
        assert_eq!(
            store.bump(&namespace).await.unwrap().value(),
            i64::MAX as u64
        );
        assert_eq!(
            store
                .read_verified_shared(&namespace)
                .await
                .unwrap()
                .value(),
            i64::MAX as u64
        );
        redis::cmd("SET")
            .arg(&key)
            .arg("01")
            .query_async::<()>(&mut connection)
            .await
            .unwrap();
        let malformed = store.catch_up_shared(client, &key, floor).await;
        let verified = store.read_verified_shared(&namespace).await;
        let stored: String = redis::cmd("GET")
            .arg(&key)
            .query_async(&mut connection)
            .await
            .unwrap();
        redis::cmd("DEL")
            .arg(&key)
            .query_async::<i64>(&mut connection)
            .await
            .unwrap();
        assert!(malformed.is_err());
        assert!(verified.is_err());
        assert_eq!(stored, "01");
    }

    #[test]
    fn generation_stats_expose_catch_up_outcomes_separately() {
        let service = CacheService::from_url(None);
        let stats = service.namespace_generations().stats();
        // Nothing observed yet: healing counters stay at zero rather than borrowing other series.
        assert_eq!(stats.shared_catch_up_writes, 0);
        assert_eq!(stats.shared_catch_up_failures, 0);

        let metrics = crate::format_cache_generation_prometheus_metrics(&stats);
        assert!(metrics.contains("rustok_cache_generation_shared_catch_up_writes_total 0"));
        assert!(metrics.contains("rustok_cache_generation_shared_catch_up_failures_total 0"));
    }
}
