use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::time::Duration;
use tokio::sync::{Mutex as AsyncMutex, broadcast};

use rustok_cache_ports::{CacheBackend, CacheBackendError, CacheResult};
#[cfg(feature = "redis-cache")]
use rustok_core::CircuitBreakerConfig;
use rustok_core::InMemoryCacheBackend;

use crate::backend_lifecycle::{
    ManagedValueBackend, VALUE_BACKENDS_RETIRED, ValueBackendAdmission, ValueBackendQuiescence,
};
use crate::backend_target::{PreparedCacheTarget, ResolvedCacheTarget};
use crate::instrumentation::InstrumentedCacheBackend;
use crate::settings::{
    CacheDeploymentBackend, CacheDeploymentMode, CacheDeploymentSource, CacheDeploymentStatus,
    CacheSettings,
};

pub const MAX_CACHE_INVALIDATION_CHANNEL_BYTES: usize = 256;
pub const MAX_CACHE_INVALIDATION_KEY_BYTES: usize = 4 * 1024;
pub const MAX_CACHE_LOAD_KEY_BYTES: usize = 512;
pub const DEFAULT_MAX_IN_FLIGHT_CACHE_LOADS: usize = 1_024;
/// Hard bound for process-local backend instances and their construction gates.
///
/// The registry prunes entries that no caller still references, so this cap only rejects a
/// deployment that genuinely holds this many live backend configurations at once.
pub const DEFAULT_MAX_SHARED_CACHE_BACKENDS: usize = 4_096;
pub use rustok_cache_embedded::MIN_CACHE_BACKEND_TTL;

#[cfg(feature = "redis-cache")]
const CACHE_REDIS_OPERATION_TIMEOUT: Duration = Duration::from_secs(2);

/// Error returned when a Redis operation fails or times out.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CacheBackendOperationError {
    #[error("{operation} timed out after {timeout_ms} ms")]
    Timeout { operation: String, timeout_ms: u128 },
    #[error("{operation} failed: {error}")]
    Execution { operation: String, error: String },
}

impl From<CacheBackendOperationError> for String {
    fn from(err: CacheBackendOperationError) -> Self {
        err.to_string()
    }
}

/// Error returned when pub/sub invalidation subscription or publishing fails.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CacheInvalidationTransportError {
    #[error("invalid cache invalidation subscription channel: {0}")]
    InvalidChannel(String),
    #[error("redis invalidation subscription is not configured")]
    NotConfigured,
    #[error("{0}")]
    Operation(#[from] CacheBackendOperationError),
    #[error("{0}")]
    Custom(String),
}

impl From<String> for CacheInvalidationTransportError {
    fn from(s: String) -> Self {
        Self::Custom(s)
    }
}

impl From<&str> for CacheInvalidationTransportError {
    fn from(s: &str) -> Self {
        Self::Custom(s.to_string())
    }
}

impl From<CacheInvalidationTransportError> for String {
    fn from(err: CacheInvalidationTransportError) -> Self {
        err.to_string()
    }
}

#[cfg(feature = "redis-cache")]
async fn redis_with_timeout<T, F, E>(
    operation: &str,
    future: F,
) -> Result<T, CacheBackendOperationError>
where
    F: Future<Output = Result<T, E>>,
    E: std::fmt::Display,
{
    tokio::time::timeout(CACHE_REDIS_OPERATION_TIMEOUT, future)
        .await
        .map_err(|_| CacheBackendOperationError::Timeout {
            operation: operation.to_string(),
            timeout_ms: CACHE_REDIS_OPERATION_TIMEOUT.as_millis(),
        })?
        .map_err(|error| CacheBackendOperationError::Execution {
            operation: operation.to_string(),
            error: error.to_string(),
        })
}

/// Identity of one backend configuration inside the shared registry.
///
/// Every factory option that changes the resulting instance is part of the key, so two callers get
/// the same backend exactly when they asked for the same backend.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct SharedBackendKey {
    pub prefix: String,
    pub ttl: Duration,
    pub max_capacity: u64,
    pub weighted: bool,
    pub metrics_enabled: bool,
    /// The breaker policy changes the instance (thresholds, cooldown, probe limit), so it must be
    /// part of the identity; otherwise a caller that asked for a different policy would be served
    /// a backend built with someone else's.
    #[cfg(feature = "redis-cache")]
    pub redis_circuit_breaker: CircuitBreakerConfig,
}

struct ConstructionGateLease {
    key: SharedBackendKey,
    gate: Arc<AsyncMutex<()>>,
    registry: Arc<StdMutex<SharedBackendRegistry>>,
}

impl Drop for ConstructionGateLease {
    fn drop(&mut self) {
        let mut registry = self
            .registry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if registry
            .construction_gates
            .get(&self.key)
            .is_some_and(|current| {
                Arc::ptr_eq(current, &self.gate) && Arc::strong_count(current) <= 2
            })
        {
            registry.construction_gates.remove(&self.key);
        }
    }
}

/// Process-local backend instances keyed by their construction options, plus the per-key gates
/// that make construction single-flight.
#[derive(Default)]
struct SharedBackendRegistry {
    backends: HashMap<SharedBackendKey, Arc<ManagedValueBackend>>,
    admission: Arc<ValueBackendAdmission>,
    construction_gates: HashMap<SharedBackendKey, Arc<AsyncMutex<()>>>,
    constructions: u64,
}

impl SharedBackendRegistry {
    // Count reserved and constructed identities once each.
    fn at_capacity(&self) -> bool {
        if self.backends.len() + self.construction_gates.len() < DEFAULT_MAX_SHARED_CACHE_BACKENDS {
            return false;
        }
        self.backends.len()
            + self
                .construction_gates
                .keys()
                .filter(|key| !self.backends.contains_key(*key))
                .count()
            >= DEFAULT_MAX_SHARED_CACHE_BACKENDS
    }

    /// Drop entries that no caller references any more.
    ///
    /// The registry itself holds exactly one strong reference per entry, so `strong_count == 1`
    /// proves the backend is dead and can be released without changing observable behavior.
    fn prune_unreferenced(&mut self) {
        self.backends
            .retain(|_, backend| Arc::strong_count(backend) > 1);
        self.construction_gates
            .retain(|_, gate| Arc::strong_count(gate) > 1);
    }
}

/// A rejected factory call cannot create an unmanaged cache or acknowledge a write.
struct RejectedSharedBackend(&'static str);

impl RejectedSharedBackend {
    fn error(&self) -> CacheBackendError {
        CacheBackendError(self.0.to_string())
    }
}

#[async_trait::async_trait]
impl CacheBackend for RejectedSharedBackend {
    async fn health(&self) -> CacheResult<()> {
        Err(self.error())
    }

    async fn get(&self, _key: &str) -> CacheResult<Option<Vec<u8>>> {
        Err(self.error())
    }

    async fn set(&self, _key: String, _value: Vec<u8>) -> CacheResult<()> {
        Err(self.error())
    }

    async fn set_with_ttl(&self, _key: String, _value: Vec<u8>, _ttl: Duration) -> CacheResult<()> {
        Err(self.error())
    }

    async fn compare_and_set(
        &self,
        _key: &str,
        _expected: &[u8],
        _value: Vec<u8>,
        _ttl: Option<Duration>,
    ) -> CacheResult<rustok_cache_ports::CacheCompareAndSetOutcome> {
        Err(self.error())
    }

    async fn invalidate(&self, _key: &str) -> CacheResult<()> {
        Err(self.error())
    }

    async fn reconcile_local_state(&self) -> CacheResult<()> {
        Err(self.error())
    }

    fn stats(&self) -> rustok_cache_ports::CacheStats {
        rustok_cache_ports::CacheStats::default()
    }
}

/// Shared cache service: the single owner of Redis configuration, backend construction and
/// invalidation for a host process.
///
/// Other modules (tenant, RBAC, rate limit, channel, …) obtain backends through this service and
/// publish invalidations through it instead of resolving Redis URLs or opening connections
/// themselves. Backends built here are process-local singletons keyed by their construction
/// options, bounded by [`DEFAULT_MAX_SHARED_CACHE_BACKENDS`].
#[derive(Clone)]
pub struct CacheService {
    // Clones share the resolved target and its client, rather than resolving
    // configuration independently. The serving target is still immutable.
    target: Arc<ResolvedCacheTarget>,
    deployment_source: CacheDeploymentSource,
    candidate_preparation: Arc<AsyncMutex<()>>,
    default_backend_options: CacheBackendOptions,
    loaders: Arc<CacheLoadCoordinator>,
    invalidations: CacheInvalidationService,
    shared_backends: Arc<StdMutex<SharedBackendRegistry>>,
    invalid_backend_configuration: Arc<AtomicU64>,
}

/// Backend construction options used by `CacheService`.
///
/// Defaults preserve the historical contract: Redis primary with in-memory fallback when
/// Redis is configured, pure in-memory otherwise, and lightweight in-process statistics
/// enabled for every returned backend.
#[derive(Debug, Clone)]
pub struct CacheBackendOptions {
    pub metrics_enabled: bool,
    #[cfg(feature = "redis-cache")]
    pub redis_circuit_breaker: CircuitBreakerConfig,
}

impl Default for CacheBackendOptions {
    fn default() -> Self {
        Self {
            metrics_enabled: true,
            #[cfg(feature = "redis-cache")]
            redis_circuit_breaker: CircuitBreakerConfig::default(),
        }
    }
}

impl CacheService {
    /// Build from environment variables (`RUSTOK_REDIS_URL` / `REDIS_URL`).
    pub fn from_env() -> Self {
        Self::from_url(None)
    }

    /// Historical auto mode: explicit URL, then environment, then memory.
    pub fn from_url(url: Option<&str>) -> Self {
        Self::from_mode(CacheDeploymentMode::Auto, url)
    }

    /// Select a deployment mode once for the lifetime of this service.
    /// Redis mode without a target remains configured but unavailable.
    pub fn from_mode(mode: CacheDeploymentMode, url: Option<&str>) -> Self {
        Self::from_mode_with_options(mode, url, CacheBackendOptions::default())
    }

    /// Compatibility constructor for predeclared application channels.
    /// Prefer owner registration through invalidations().declare_candidate_channel().
    /// Invalid legacy declarations reject candidate preparation, not serving I/O.
    pub fn from_mode_with_candidate_channels(
        mode: CacheDeploymentMode,
        url: Option<&str>,
        channels: &'static [&'static str],
    ) -> Self {
        let service = Self::from_mode(mode, url);
        for channel in channels {
            if service
                .invalidations
                .declare_candidate_channel(channel)
                .is_err()
            {
                service
                    .invalidations
                    .candidate_channels
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .invalid_initial_declaration = true;
                break;
            }
        }
        service
    }

    pub fn from_url_with_options(url: Option<&str>, options: CacheBackendOptions) -> Self {
        Self::from_mode_with_options(CacheDeploymentMode::Auto, url, options)
    }

    pub fn from_mode_with_options(
        mode: CacheDeploymentMode,
        url: Option<&str>,
        options: CacheBackendOptions,
    ) -> Self {
        let (redis_url, source) = mode.resolve_target(url);
        Self::from_resolved_mode(mode, redis_url, source, options)
    }

    fn from_resolved_mode(
        mode: CacheDeploymentMode,
        redis_url: Option<String>,
        deployment_source: CacheDeploymentSource,
        options: CacheBackendOptions,
    ) -> Self {
        let target = Arc::new(ResolvedCacheTarget::new(mode, redis_url));
        let invalidations = CacheInvalidationService::new(Arc::clone(&target));
        Self {
            target,
            deployment_source,
            candidate_preparation: Arc::new(AsyncMutex::new(())),
            default_backend_options: options,
            loaders: Arc::new(CacheLoadCoordinator::default()),
            invalidations,
            shared_backends: Arc::new(StdMutex::new(SharedBackendRegistry::default())),
            invalid_backend_configuration: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Verify an explicit, deployment-authorized candidate without changing
    /// the serving target, invalidation transport or generation authority.
    /// Callers own authorization and secret resolution. Cross-target activation is not available.
    pub async fn prepare_value_backend_target(
        &self,
        mode: CacheDeploymentMode,
        redis_url: Option<&str>,
    ) -> rustok_core::Result<PreparedCacheTarget> {
        let _preparation = self.candidate_preparation.try_lock().map_err(|_| {
            rustok_core::Error::Cache("another cache candidate preparation is in progress".into())
        })?;
        let admission = self.value_backend_admission();
        let _lease = admission.admit()?;
        let (revision, prefixes) = {
            let registry = self
                .shared_registry()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut prefixes = if mode == CacheDeploymentMode::Redis {
                registry
                    .backends
                    .keys()
                    .map(|key| key.prefix.clone())
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            prefixes.sort_unstable();
            prefixes.dedup();
            (registry.admission.activation_revision(), prefixes)
        };
        let channels = self.invalidations.candidate_channel_snapshot()?;
        let channel_refs: Vec<&str> = channels.iter().map(String::as_str).collect();
        let candidate = PreparedCacheTarget::prepare(
            mode,
            redis_url,
            self.default_backend_options(),
            &admission,
            revision,
            &prefixes,
            &channel_refs,
        )
        .await?;
        if admission.is_retired() {
            return Err(rustok_core::Error::Cache(VALUE_BACKENDS_RETIRED.into()));
        }
        // A newly declared owner may have introduced a channel that was not
        // probed. Do not return incomplete evidence as a successful preparation.
        self.invalidations
            .ensure_candidate_channel_snapshot(&channels)?;
        Ok(candidate)
    }

    /// Atomically replace all registered value targets in an explicitly
    /// memory-only runtime. Existing handles and the local invalidation bus
    /// retain their identity. No Redis authority or deployment policy changes.
    /// The caller owns operational authorization; no admin endpoint invokes this.
    /// The timeout bounds local drain and unpublished replacement preparation.
    pub async fn activate_memory_value_backend_target(
        &self,
        candidate: PreparedCacheTarget,
        timeout: Duration,
    ) -> rustok_core::Result<usize> {
        use rustok_core::Error;

        if self.deployment_mode() != CacheDeploymentMode::Memory
            || candidate.deployment_mode() != CacheDeploymentMode::Memory
        {
            return Err(Error::Cache(
                "only explicit memory-to-memory cache activation is supported".into(),
            ));
        }
        if timeout.is_zero() {
            return Err(Error::Cache(
                "cache activation timeout must be positive".into(),
            ));
        }

        let deadline = tokio::time::Instant::now()
            .checked_add(timeout)
            .ok_or_else(|| Error::Cache("cache activation deadline overflow".into()))?;
        // Reject unrelated or stale candidates without interrupting serving I/O.
        {
            let registry = self
                .shared_registry()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !candidate.matches(
                &registry.admission,
                registry.admission.activation_revision(),
            ) {
                return Err(Error::Cache("cache candidate is foreign or stale".into()));
            }
        }

        tokio::time::timeout_at(deadline, async {
            let admission = self.value_backend_admission();
            let barrier = admission.quiesce(timeout).await?;
            let (revision, handles) = {
                let registry = self
                    .shared_registry()
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if registry.admission.is_retired() {
                    return Err(Error::Cache(VALUE_BACKENDS_RETIRED.into()));
                }
                if !candidate.matches(
                    &registry.admission,
                    registry.admission.activation_revision(),
                ) {
                    return Err(Error::Cache("cache candidate is foreign or stale".into()));
                }
                let next = registry
                    .admission
                    .activation_revision()
                    .checked_add(1)
                    .ok_or_else(|| Error::Cache("cache activation revision exhausted".into()))?;
                // Strong references prevent pruning during preparation; the
                // exclusive barrier prevents publication of new handles.
                let handles = registry
                    .backends
                    .iter()
                    .map(|(key, handle)| (key.clone(), Arc::clone(handle)))
                    .collect::<Vec<_>>();
                (next, handles)
            };

            let mut replacements = Vec::with_capacity(handles.len());
            for (key, handle) in handles {
                let backend = self.build_shared_value_backend(&key).await;
                backend.health().await?;
                replacements.push((
                    handle,
                    crate::backend_lifecycle::ValueBackendTarget::new(backend),
                ));
            }

            // No await or fallible preparation after the first replacement.
            // Retirement and publication use the same registry lock. No
            // admitted operation can observe a partially replaced target set.
            let old_targets = {
                let registry = self
                    .shared_registry()
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if registry.admission.is_retired() {
                    return Err(Error::Cache(VALUE_BACKENDS_RETIRED.into()));
                }
                if tokio::time::Instant::now() >= deadline {
                    return Err(Error::Cache("cache activation timed out".into()));
                }
                let mut old = Vec::with_capacity(replacements.len());
                for (handle, target) in replacements {
                    old.push(handle.replace_quiesced_target(target, &barrier));
                }
                barrier.publish_activation(revision);
                old
            };
            let count = old_targets.len();
            drop(old_targets);
            drop(barrier);
            Ok(count)
        })
        .await
        .map_err(|_| Error::Cache("cache activation timed out".into()))?
    }

    /// Internal target identity shared by the value factory, namespace
    /// generation store and invalidation transport.
    pub(crate) fn resolved_target(&self) -> &Arc<ResolvedCacheTarget> {
        &self.target
    }

    /// Requested deployment policy; effective mode is derived from the target.
    pub fn deployment_mode(&self) -> CacheDeploymentMode {
        self.target.mode
    }

    /// Report the serving deployment selected at startup without probing Redis or
    /// disclosing its address or credentials. Reachability belongs to health.
    pub fn deployment_status(&self) -> CacheDeploymentStatus {
        CacheDeploymentStatus {
            backend: if self.redis_required() {
                CacheDeploymentBackend::Redis
            } else {
                CacheDeploymentBackend::Memory
            },
            source: self.deployment_source,
            restart_required: true,
        }
    }

    /// Redis is required by policy or was selected by automatic resolution.
    pub(crate) fn redis_required(&self) -> bool {
        self.target.redis_required()
    }

    /// Effective admin projection without another environment lookup.
    pub fn settings_projection(&self) -> CacheSettings {
        let mut settings = CacheSettings::for_resolved_target(self.redis_url());
        if self.redis_required() && self.redis_url().is_none() {
            settings.mode = crate::DEFAULT_REDIS_MODE.to_string();
            settings.redis_host.clear();
        }
        settings
    }

    pub(crate) fn get_shared_backend(
        &self,
        key: &SharedBackendKey,
    ) -> Option<Arc<dyn CacheBackend>> {
        self.shared_registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .backends
            .get(key)
            .map(|backend| Arc::clone(backend) as Arc<dyn CacheBackend>)
    }

    fn shared_registry(&self) -> &StdMutex<SharedBackendRegistry> {
        &self.shared_backends
    }

    /// Publish a backend while its construction lease reserves the identity.
    fn insert_shared_backend(
        &self,
        key: SharedBackendKey,
        backend: Arc<dyn CacheBackend>,
    ) -> Arc<dyn CacheBackend> {
        let mut registry = self
            .shared_registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        if registry.admission.is_retired() {
            return Arc::new(RejectedSharedBackend(VALUE_BACKENDS_RETIRED));
        }
        if let Some(existing) = registry.backends.get(&key) {
            return Arc::clone(existing) as Arc<dyn CacheBackend>;
        }
        debug_assert!(registry.construction_gates.contains_key(&key));
        let handle = Arc::new(ManagedValueBackend::new(
            backend,
            Arc::clone(&registry.admission),
        ));
        registry.backends.insert(key, Arc::clone(&handle));
        registry.constructions = registry.constructions.saturating_add(1);
        handle
    }

    /// Build a backend at most once per construction key.
    ///
    /// Two concurrent callers for the same `(prefix, ttl, capacity, metrics)` options must not
    /// observe independent fallback trackers or open duplicate Redis connections, so construction is
    /// single-flight per key rather than check-then-act.
    pub(crate) async fn shared_backend_slot<F, Fut>(
        &self,
        key: SharedBackendKey,
        build: F,
    ) -> Arc<dyn CacheBackend>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Arc<dyn CacheBackend>>,
    {
        if let Some(existing) = self.get_shared_backend(&key) {
            return existing;
        }

        let Some(gate) = self.construction_gate(&key) else {
            if self.value_backends_retired() {
                return Arc::new(RejectedSharedBackend(VALUE_BACKENDS_RETIRED));
            }
            tracing::error!(
                maximum = DEFAULT_MAX_SHARED_CACHE_BACKENDS,
                prefix = %key.prefix,
                "Shared cache backend registry capacity exhausted"
            );
            return Arc::new(RejectedSharedBackend(
                "shared cache backend registry capacity exhausted",
            ));
        };
        let _guard = gate.gate.lock().await;
        if self.value_backends_retired() {
            return Arc::new(RejectedSharedBackend(VALUE_BACKENDS_RETIRED));
        }
        if let Some(existing) = self.get_shared_backend(&key) {
            return existing;
        }

        let admission = self.value_backend_admission();
        let Ok(_lease) = admission.admit_waiting().await else {
            return Arc::new(RejectedSharedBackend(VALUE_BACKENDS_RETIRED));
        };
        let backend = build().await;
        self.insert_shared_backend(key, backend)
    }

    fn construction_gate(&self, key: &SharedBackendKey) -> Option<ConstructionGateLease> {
        let mut registry = self
            .shared_registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if registry.admission.is_retired() {
            return None;
        }
        let gate = if let Some(existing) = registry.construction_gates.get(key) {
            Arc::clone(existing)
        } else {
            if !registry.backends.contains_key(key) && registry.at_capacity() {
                registry.prune_unreferenced();
                if !registry.backends.contains_key(key) && registry.at_capacity() {
                    return None;
                }
            }
            let gate = Arc::new(AsyncMutex::new(()));
            registry
                .construction_gates
                .insert(key.clone(), Arc::clone(&gate));
            gate
        };
        Some(ConstructionGateLease {
            key: key.clone(),
            gate,
            registry: Arc::clone(&self.shared_backends),
        })
    }

    /// Number of distinct backend configurations built through the shared registry.
    ///
    /// Exposed so hosts and tests can prove that concurrent factory calls are single-flight and
    /// that long-lived processes do not rebuild backends for unchanged configuration.
    pub fn shared_backend_construction_count(&self) -> u64 {
        self.shared_registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .constructions
    }

    pub fn shared_backend_registry_len(&self) -> usize {
        self.shared_registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .backends
            .len()
    }

    /// Release unreferenced backends and inactive construction gates.
    /// This is not a configuration reload or backend-generation switch.
    pub fn clear_shared_backends(&self) {
        let mut registry = self
            .shared_registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        registry.prune_unreferenced();
    }

    /// Whether the runtime has terminally closed shared value-cache admission.
    /// Explicit memory caches and distributed coordination are separate capabilities.
    pub fn value_backends_retired(&self) -> bool {
        self.value_backend_admission().is_retired()
    }

    pub(crate) fn value_backend_admission(&self) -> Arc<ValueBackendAdmission> {
        Arc::clone(
            &self
                .shared_registry()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .admission,
        )
    }

    /// Temporarily close value-backend I/O and construction admission and drain
    /// admitted local futures. The deadline bounds acquisition, not the guard
    /// lifetime. Dropping the guard restores admission unless retired.
    /// No target, generation or transport is changed. Do not await new backend
    /// construction or invalidation under this guard, or acquire this guard
    /// from an admitted backend operation.
    pub async fn quiesce_value_backends(
        &self,
        timeout: Duration,
    ) -> rustok_core::Result<ValueBackendQuiescence> {
        Ok(self.value_backend_admission().quiesce(timeout).await?)
    }

    /// Wait for all admitted value-backend I/O and construction futures to
    /// settle after terminal retirement. The host owns the timeout.
    /// This is a local future drain, not proof that remote commands did not execute.
    pub async fn wait_for_retired_value_backends(&self) -> rustok_core::Result<()> {
        Ok(self.value_backend_admission().wait_retired().await?)
    }

    /// Terminally retire all deployment-selected value backends, including handles
    /// retained by consumers. Construction admitted earlier cannot publish a target
    /// after this boundary. Already admitted I/O may settle against the old target,
    /// but its result is rejected if retirement intervened. No mode switch or
    /// distributed invalidation is performed by this operation.
    pub fn retire_value_backends(&self) {
        let retired = {
            let mut registry = self
                .shared_registry()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            registry.admission.retire();
            std::mem::take(&mut registry.backends)
        };
        for handle in retired.into_values() {
            handle.release_retired_target();
        }
    }

    /// Reconcile degradation-aware local cache state with the shared primary.
    ///
    /// Hosts call this after an explicit confirmation that Redis answered (a successful status
    /// probe does it automatically). A backend that suspended reads because unsynchronized local
    /// mutations exceeded its bounded capacity resumes only when this returns `Ok`; failures are
    /// reported so readiness stays degraded instead of silently serving possibly stale bytes.
    #[tracing::instrument(skip(self))]
    pub async fn reconcile_local_state(&self) -> rustok_core::Result<usize> {
        let backends: Vec<Arc<ManagedValueBackend>> = {
            let registry = self
                .shared_registry()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if registry.admission.is_retired() {
                return Err(rustok_core::Error::Cache(
                    VALUE_BACKENDS_RETIRED.to_string(),
                ));
            }
            registry.backends.values().cloned().collect()
        };

        let mut reconciled = 0usize;
        let mut failures = Vec::new();
        for backend in backends {
            match backend.reconcile_local_state().await {
                Ok(()) => reconciled = reconciled.saturating_add(1),
                Err(error) => failures.push(error.to_string()),
            }
        }

        if failures.is_empty() {
            if self.value_backends_retired() {
                return Err(rustok_core::Error::Cache(
                    VALUE_BACKENDS_RETIRED.to_string(),
                ));
            }
            return Ok(reconciled);
        }
        Err(rustok_core::Error::Cache(format!(
            "cache local state reconciliation failed for {} backend(s): {}",
            failures.len(),
            failures.join("; ")
        )))
    }

    /// Returns `true` if a Redis connection is available.
    pub fn has_redis(&self) -> bool {
        #[cfg(feature = "redis-cache")]
        {
            self.target.redis_client.is_some()
        }
        #[cfg(not(feature = "redis-cache"))]
        {
            false
        }
    }

    /// Returns the resolved Redis URL, if any.
    pub fn redis_url(&self) -> Option<&str> {
        self.target.redis_url.as_deref()
    }

    /// Returns the default backend options used by `backend()`.
    pub fn default_backend_options(&self) -> &CacheBackendOptions {
        &self.default_backend_options
    }

    /// Returns a reference to the underlying Redis client, if available.
    #[cfg(feature = "redis-cache")]
    pub(crate) fn redis_client(&self) -> Option<&redis::Client> {
        self.target.redis_client.as_ref()
    }

    /// Reject degenerate backend configuration loudly and return the effective values.
    ///
    /// A zero TTL means every write expires immediately and a zero capacity means every entry is
    /// evicted immediately; both silently turn the cache into a permanent miss and are reachable from
    /// operator configuration. They are counted, logged and floored to the smallest usable value so
    /// the defect is visible in metrics instead of degrading silently.
    pub fn validated_backend_configuration(
        &self,
        prefix: &str,
        ttl: Duration,
        capacity: u64,
    ) -> (Duration, u64) {
        if ttl.is_zero() || capacity == 0 {
            self.invalid_backend_configuration
                .fetch_add(1, Ordering::Relaxed);
            tracing::error!(
                prefix,
                ttl_ms = ttl.as_millis(),
                capacity,
                zero_ttl = ttl.is_zero(),
                zero_capacity = capacity == 0,
                "Invalid cache backend configuration; applying the documented minimum TTL and capacity"
            );
        }
        let effective_ttl = if ttl.is_zero() {
            MIN_CACHE_BACKEND_TTL
        } else {
            ttl
        };
        (effective_ttl, capacity.max(1))
    }

    /// Number of backend factory calls that received degenerate configuration.
    pub fn invalid_backend_configuration_total(&self) -> u64 {
        self.invalid_backend_configuration.load(Ordering::Relaxed)
    }

    /// Create a cache backend with the given prefix, TTL, and capacity.
    ///
    /// Redis backends reuse the client owned by this service. When Redis is unavailable,
    /// request paths retain the bounded in-memory fallback while health remains degraded.
    pub async fn backend(
        &self,
        prefix: &str,
        ttl: Duration,
        max_capacity: u64,
    ) -> Arc<dyn CacheBackend> {
        self.backend_shared_client(prefix, ttl, max_capacity).await
    }

    /// Create a cache backend with per-call construction options.
    pub async fn backend_with_options(
        &self,
        prefix: &str,
        ttl: Duration,
        max_capacity: u64,
        options: CacheBackendOptions,
    ) -> Arc<dyn CacheBackend> {
        self.backend_shared_client_with_options(prefix, ttl, max_capacity, options)
            .await
    }

    /// Create a pure in-memory backend (no Redis).
    pub fn memory_backend(&self, ttl: Duration, max_capacity: u64) -> Arc<dyn CacheBackend> {
        let (ttl, max_capacity) = self.validated_backend_configuration("memory", ttl, max_capacity);
        let backend = Arc::new(InMemoryCacheBackend::new(ttl, max_capacity));
        if self.default_backend_options.metrics_enabled {
            Arc::new(InstrumentedCacheBackend::new("memory", backend))
        } else {
            backend
        }
    }

    /// Load a cache entry with per-key request coalescing.
    ///
    /// The first caller for a missing key runs `loader`; concurrent callers for the same key
    /// and backend wait for that fill and then read the populated backend. Different backend
    /// instances are deliberately isolated even when their user-facing keys are identical.
    /// Empty/oversized keys and excess unique in-flight keys fail before running the loader.
    pub async fn load_or_fill<F, Fut>(
        &self,
        backend: Arc<dyn CacheBackend>,
        key: impl Into<String>,
        ttl: Option<Duration>,
        loader: F,
    ) -> rustok_core::Result<CacheLoadResult>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = rustok_core::Result<Vec<u8>>>,
    {
        let key = key.into();
        validate_cache_load_key(&key)?;
        // Backends interpret a zero TTL as deletion, which would make every caller a permanent
        // leader and report `Filled` for a value that was never stored.
        if ttl.is_some_and(|ttl| ttl.is_zero()) {
            return Err(rustok_core::Error::Cache(
                "cache load TTL must be greater than zero; use unbounded caching instead"
                    .to_string(),
            ));
        }
        tracing::debug!(
            key = %key,
            ttl_ms = ttl.map(|t| t.as_millis()),
            "load_or_fill cache entry"
        );
        self.loaders.load_or_fill(backend, key, ttl, loader).await
    }

    /// Returns the generic cache invalidation coordination service.
    ///
    /// Hosts and modules should use this capability for cross-instance cache invalidation
    /// instead of opening Redis pub/sub clients directly at each call site.
    pub fn invalidations(&self) -> CacheInvalidationService {
        self.invalidations.clone()
    }

    /// Stable clone-shared identity for process-local generation store ownership.
    ///
    /// The opaque token keeps the coordinator allocation alive while it is registered, preventing
    /// address reuse from attaching a new `CacheService` to stale generation snapshots.
    /// The token is opaque: compare owners using Arc::ptr_eq, and never persist
    /// pointer addresses. Acquiring it does not construct a value backend or
    /// perform I/O. Generation-backed dedupe adapters must use this identity.
    pub fn generation_store_identity(&self) -> Arc<dyn std::any::Any + Send + Sync> {
        self.loaders.clone()
    }

    /// Publish a cache invalidation message on a namespaced channel.
    ///
    /// With Redis enabled this publishes to Redis pub/sub; in all builds it also notifies
    /// local subscribers so tests and single-instance runtimes use the same contract.
    #[tracing::instrument(skip(self, message), fields(channel = %message.channel, key = %message.key))]
    pub async fn publish_invalidation(
        &self,
        message: CacheInvalidationMessage,
    ) -> Result<CacheInvalidationOutcome, CacheInvalidationError> {
        tracing::debug!(
            channel = %message.channel,
            key = %message.key,
            "Publishing cache invalidation"
        );
        self.invalidations.publish(message).await
    }

    /// Returns currently tracked in-flight loader keys.
    ///
    /// This is primarily an operability/debugging signal; entries are removed once a fill
    /// completes, errors, or is cancelled and all waiters release their gate leases.
    pub async fn in_flight_loads(&self) -> usize {
        self.loaders.in_flight()
    }

    /// Render capability-level Prometheus metrics for the cache runtime.
    ///
    /// Backend-specific hit/miss counters remain exposed by each host-owned backend via
    /// `CacheBackend::stats()`. These service metrics cover central lifecycle signals that
    /// are not tied to a single backend instance: Redis health/configuration, default
    /// instrumentation state, and in-flight anti-stampede loaders.
    pub async fn prometheus_metrics(&self) -> String {
        format_cache_service_prometheus_metrics(
            &self.health().await,
            self.in_flight_loads().await,
            &self.invalidations.stats(),
            self.invalid_backend_configuration_total(),
        )
    }

    /// Health check backed by the canonical Redis lifecycle status.
    pub async fn health(&self) -> CacheHealthReport {
        let status = self.redis_status().await;
        CacheHealthReport {
            redis_configured: status.url_present,
            redis_healthy: status.connectivity_healthy,
            redis_error: status.last_error,
            redis_recovery_pending: status.generation_recovery_pending,
            redis_recovery_error: status.recovery_error,
            metrics_enabled: self.default_backend_options.metrics_enabled,
            #[cfg(feature = "redis-cache")]
            redis_circuit_breaker_failure_threshold: self
                .default_backend_options
                .redis_circuit_breaker
                .failure_threshold,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheInvalidationMessage {
    pub channel: String,
    pub key: String,
}

impl CacheInvalidationMessage {
    pub fn new(channel: impl Into<String>, key: impl Into<String>) -> Self {
        Self {
            channel: channel.into(),
            key: key.into(),
        }
    }

    /// Build a validated invalidation message.
    pub fn try_new(
        channel: impl Into<String>,
        key: impl Into<String>,
    ) -> Result<Self, CacheInvalidationMessageError> {
        let message = Self::new(channel, key);
        message.validate()?;
        Ok(message)
    }

    pub fn validate(&self) -> Result<(), CacheInvalidationMessageError> {
        if self.channel.trim().is_empty() {
            return Err(CacheInvalidationMessageError::EmptyChannel);
        }
        if self.channel.len() > MAX_CACHE_INVALIDATION_CHANNEL_BYTES {
            return Err(CacheInvalidationMessageError::ChannelTooLong {
                length: self.channel.len(),
                maximum: MAX_CACHE_INVALIDATION_CHANNEL_BYTES,
            });
        }
        if self.key.trim().is_empty() {
            return Err(CacheInvalidationMessageError::EmptyKey);
        }
        if self.key.len() > MAX_CACHE_INVALIDATION_KEY_BYTES {
            return Err(CacheInvalidationMessageError::KeyTooLong {
                length: self.key.len(),
                maximum: MAX_CACHE_INVALIDATION_KEY_BYTES,
            });
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheInvalidationMessageError {
    EmptyChannel,
    ChannelTooLong { length: usize, maximum: usize },
    EmptyKey,
    KeyTooLong { length: usize, maximum: usize },
}

impl std::fmt::Display for CacheInvalidationMessageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyChannel => f.write_str("cache invalidation channel must not be empty"),
            Self::ChannelTooLong { length, maximum } => write!(
                f,
                "cache invalidation channel is {length} bytes; maximum is {maximum}"
            ),
            Self::EmptyKey => f.write_str("cache invalidation key must not be empty"),
            Self::KeyTooLong { length, maximum } => write!(
                f,
                "cache invalidation key is {length} bytes; maximum is {maximum}"
            ),
        }
    }
}

impl std::error::Error for CacheInvalidationMessageError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheInvalidationOutcome {
    /// Receivers eligible to receive this channel, including wildcard observers.
    /// This is enqueue evidence, not proof that a consumer applied the message.
    pub local_subscribers: usize,
    pub redis_published: bool,
}

impl CacheInvalidationOutcome {
    /// A successful local-only publication still requires the caller's canonical
    /// listener to be healthy when its delivery policy depends on that listener.
    pub fn is_local_only(&self) -> bool {
        !self.redis_published
    }

    /// A successful local-only publish without an eligible receiver is not a
    /// notification of the affected namespace. Shared transport failures are
    /// returned as errors from the publishing API, never as local-only success.
    pub fn local_delivery_missing(&self) -> bool {
        self.is_local_only() && self.local_subscribers == 0
    }
}

type LocalInvalidationChannels =
    StdMutex<HashMap<String, broadcast::Sender<CacheInvalidationMessage>>>;
const LOCAL_INVALIDATION_CAPACITY: usize = 256;

/// Worker requirements of the selected invalidation transport. Having a
/// client only admits a subscription attempt; it is not readiness evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheInvalidationSubscriptionPlan {
    LocalOnly,
    SharedUnavailable,
    SharedAvailable,
}

impl CacheInvalidationSubscriptionPlan {
    pub fn requires_shared_delivery(self) -> bool {
        self != Self::LocalOnly
    }

    pub fn can_start_shared_worker(self) -> bool {
        self == Self::SharedAvailable
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheInvalidationStats {
    /// Messages forwarded to the process-local broadcast bus, independent of subscriber count
    /// (the Prometheus series keeps its historical name for dashboard compatibility).
    pub local_published_total: u64,
    pub redis_publish_success_total: u64,
    pub redis_publish_failure_total: u64,
    pub rejected_total: u64,
}

#[derive(Clone)]
pub struct CacheInvalidationService {
    target: Arc<ResolvedCacheTarget>,
    /// Reused publish connection. Opening a connection per `PUBLISH` turns a burst of
    /// invalidations into a connection storm and adds handshake latency to every fan-out.
    #[cfg(feature = "redis-cache")]
    publish_manager: Arc<AsyncMutex<Option<redis::aio::ConnectionManager>>>,
    // Wildcard observers keep the legacy all-channel stream. Typed subscribers
    // use separate bounded queues so unrelated traffic cannot mask missing
    // receivers or force cache reconciliation through unrelated lag.
    local: broadcast::Sender<CacheInvalidationMessage>,
    local_channels: Arc<LocalInvalidationChannels>,
    // Process-lifetime declarations are independent of live receivers. Keep
    // coverage across disconnects/restarts and memory-only deployments.
    candidate_channels: Arc<StdMutex<CandidateInvalidationChannels>>,
    stats: Arc<CacheInvalidationMetrics>,
}

#[derive(Default)]
struct CandidateInvalidationChannels {
    channels: BTreeSet<String>,
    // The legacy infallible constructor cannot report invalid input immediately.
    invalid_initial_declaration: bool,
}

impl CandidateInvalidationChannels {
    fn declare(&mut self, channel: &str) -> rustok_core::Result<()> {
        CacheInvalidationMessage::try_new(channel, "subscription-probe").map_err(|_| {
            rustok_core::Error::Cache("invalid candidate application channel".into())
        })?;
        if self.channels.contains(channel) {
            return Ok(());
        }
        if self.channels.len() >= crate::DEFAULT_MAX_TRACKED_INVALIDATION_CHANNELS {
            return Err(rustok_core::Error::Cache(
                "candidate invalidation channel inventory exceeds capacity".into(),
            ));
        }
        self.channels.insert(channel.to_owned());
        Ok(())
    }

    fn snapshot(&self) -> rustok_core::Result<Vec<String>> {
        if self.invalid_initial_declaration {
            return Err(rustok_core::Error::Cache(
                "invalid initial candidate invalidation channel declaration".into(),
            ));
        }
        Ok(self.channels.iter().cloned().collect())
    }

    fn ensure_current(&self, snapshot: &[String]) -> rustok_core::Result<()> {
        // The inventory is append-only; equal cardinality proves the sampled
        // set is still current. Never remove a declared channel to make room.
        if self.invalid_initial_declaration || self.channels.len() != snapshot.len() {
            return Err(rustok_core::Error::Cache(
                "candidate invalidation channel inventory changed; prepare again".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Default)]
struct CacheInvalidationMetrics {
    local_published_total: AtomicU64,
    redis_publish_success_total: AtomicU64,
    redis_publish_failure_total: AtomicU64,
    rejected_total: AtomicU64,
}

impl CacheInvalidationService {
    fn new(target: Arc<ResolvedCacheTarget>) -> Self {
        let (local, _) = broadcast::channel(LOCAL_INVALIDATION_CAPACITY);
        Self {
            target,
            #[cfg(feature = "redis-cache")]
            publish_manager: Arc::new(AsyncMutex::new(None)),
            local,
            local_channels: Arc::new(StdMutex::new(HashMap::new())),
            candidate_channels: Arc::new(StdMutex::new(CandidateInvalidationChannels::default())),
            stats: Arc::new(CacheInvalidationMetrics::default()),
        }
    }

    /// Register an exact application subscription requirement before admitting
    /// an owner invalidation listener, including in memory-only mode.
    /// Declaration is idempotent, bounded, shared across clones and retained
    /// for the runtime lifetime. Saturation rejects new declarations rather
    /// than dropping an existing owner's candidate probe coverage.
    /// This does not subscribe, publish, or establish durable owner readiness.
    pub fn declare_candidate_channel(&self, channel: &str) -> rustok_core::Result<()> {
        self.candidate_channels
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .declare(channel)
    }

    fn candidate_channel_snapshot(&self) -> rustok_core::Result<Vec<String>> {
        self.candidate_channels
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .snapshot()
    }

    fn ensure_candidate_channel_snapshot(&self, snapshot: &[String]) -> rustok_core::Result<()> {
        self.candidate_channels
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .ensure_current(snapshot)
    }

    /// Report required worker topology without exposing the transport SDK.
    /// Configuration is immutable for this service. In particular, a failed
    /// client construction must not become a local-only topology.
    pub fn subscription_plan(&self) -> CacheInvalidationSubscriptionPlan {
        if !self.target.redis_required() {
            return CacheInvalidationSubscriptionPlan::LocalOnly;
        }
        #[cfg(feature = "redis-cache")]
        if self.target.redis_client.is_some() {
            return CacheInvalidationSubscriptionPlan::SharedAvailable;
        }
        CacheInvalidationSubscriptionPlan::SharedUnavailable
    }

    pub fn subscribe_local(&self) -> broadcast::Receiver<CacheInvalidationMessage> {
        self.local.subscribe()
    }

    pub fn subscribe_local_channel(
        &self,
        channel: impl Into<String>,
    ) -> LocalCacheInvalidationSubscription {
        let channel = channel.into();
        let receiver = self
            .local_channels
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(channel.clone())
            .or_insert_with(|| broadcast::channel(LOCAL_INVALIDATION_CAPACITY).0)
            .subscribe();
        LocalCacheInvalidationSubscription {
            channel,
            receiver: Some(receiver),
            channels: Arc::downgrade(&self.local_channels),
        }
    }

    pub fn stats(&self) -> CacheInvalidationStats {
        CacheInvalidationStats {
            local_published_total: self.stats.local_published_total.load(Ordering::Relaxed),
            redis_publish_success_total: self
                .stats
                .redis_publish_success_total
                .load(Ordering::Relaxed),
            redis_publish_failure_total: self
                .stats
                .redis_publish_failure_total
                .load(Ordering::Relaxed),
            rejected_total: self.stats.rejected_total.load(Ordering::Relaxed),
        }
    }

    #[cfg(feature = "redis-cache")]
    pub async fn consume_subscription<F, Fut>(
        &self,
        channel: &str,
        handler: F,
    ) -> Result<(), CacheInvalidationTransportError>
    where
        F: FnMut(CacheInvalidationMessage) -> Fut,
        Fut: Future<Output = ()>,
    {
        self.consume_subscription_with_ready(channel, || async {}, handler)
            .await
    }

    #[cfg(feature = "redis-cache")]
    pub async fn consume_subscription_with_ready<F, Fut, R, ReadyFut>(
        &self,
        channel: &str,
        ready: R,
        handler: F,
    ) -> Result<(), CacheInvalidationTransportError>
    where
        F: FnMut(CacheInvalidationMessage) -> Fut,
        Fut: Future<Output = ()>,
        R: FnOnce() -> ReadyFut,
        ReadyFut: Future<Output = ()>,
    {
        self.consume_subscription_with_recovery(
            channel,
            || async {
                ready().await;
                Ok(())
            },
            handler,
        )
        .await
    }

    /// Subscribe before recovering the durable owner state. A failed recovery
    /// closes the connection before any buffered messages reach the handler.
    /// The owner supervisor must retry with a fresh subscription and recovery.
    /// This is not a durable acknowledgement or a cutover receipt by itself.
    #[cfg(feature = "redis-cache")]
    pub async fn consume_subscription_with_recovery<F, Fut, R, ReadyFut>(
        &self,
        channel: &str,
        recover: R,
        mut handler: F,
    ) -> Result<(), CacheInvalidationTransportError>
    where
        F: FnMut(CacheInvalidationMessage) -> Fut,
        Fut: Future<Output = ()>,
        R: FnOnce() -> ReadyFut,
        ReadyFut: Future<Output = Result<(), CacheInvalidationTransportError>>,
    {
        if let Err(error) = CacheInvalidationMessage::try_new(channel, "subscription-probe") {
            self.stats.rejected_total.fetch_add(1, Ordering::Relaxed);
            return Err(CacheInvalidationTransportError::InvalidChannel(format!(
                "{error:?}"
            )));
        }

        // Shared subscriptions cannot bypass the owner declaration even if
        // their caller omitted the explicit memory-mode startup registration.
        self.declare_candidate_channel(channel)
            .map_err(|error| CacheInvalidationTransportError::Custom(error.to_string()))?;

        let Some(client) = &self.target.redis_client else {
            return Err(CacheInvalidationTransportError::NotConfigured);
        };

        let mut pubsub = open_redis_invalidation_subscription(client, channel).await?;

        recover().await?;

        let mut messages = pubsub.on_message();
        use futures_util::StreamExt;

        while let Some(msg) = messages.next().await {
            let payload: Result<String, _> = msg.get_payload();
            let Ok(key) = payload else {
                tracing::warn!(
                    channel = channel,
                    "Ignoring cache invalidation message with non-string payload"
                );
                continue;
            };

            match CacheInvalidationMessage::try_new(channel, key) {
                Ok(message) => handler(message).await,
                Err(error) => {
                    tracing::warn!(
                        ?error,
                        channel = channel,
                        "Ignoring invalid cache invalidation message from Redis pub/sub"
                    );
                    self.stats.rejected_total.fetch_add(1, Ordering::Relaxed);
                }
            }
        }

        Err(CacheInvalidationTransportError::Custom(
            "pubsub stream closed".to_string(),
        ))
    }

    /// Publish one validated invalidation to local subscribers and, when configured, to Redis.
    ///
    /// Local delivery is always attempted first so single-instance runtimes and tests use the same
    /// contract. A configured-but-unreachable Redis is reported as an error: acknowledging a
    /// best-effort fan-out as success would let other instances keep stale entries without any
    /// signal to the caller.
    #[tracing::instrument(skip(self, message), fields(channel = %message.channel, key = %message.key))]
    pub async fn publish(
        &self,
        message: CacheInvalidationMessage,
    ) -> Result<CacheInvalidationOutcome, CacheInvalidationError> {
        if let Err(error) = message.validate() {
            tracing::warn!(?error, "Rejected invalid cache invalidation message");
            self.stats.rejected_total.fetch_add(1, Ordering::Relaxed);
            return Err(CacheInvalidationError::InvalidMessage(error));
        }

        let local_subscribers = {
            // Serialize both enqueue operations and typed receiver registration.
            // The shared transport is intentionally outside this synchronous gate.
            let channels = self
                .local_channels
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let wildcard = self.local.send(message.clone()).unwrap_or(0);
            let matching = channels
                .get(&message.channel)
                .map_or(0, |sender| sender.send(message.clone()).unwrap_or(0));
            wildcard.saturating_add(matching)
        };
        self.stats
            .local_published_total
            .fetch_add(1, Ordering::Relaxed);

        #[cfg(feature = "redis-cache")]
        if let Some(client) = &self.target.redis_client {
            return match self.publish_shared(client, &message).await {
                Ok(()) => {
                    self.stats
                        .redis_publish_success_total
                        .fetch_add(1, Ordering::Relaxed);
                    Ok(CacheInvalidationOutcome {
                        local_subscribers,
                        redis_published: true,
                    })
                }
                Err(detail) => {
                    self.stats
                        .redis_publish_failure_total
                        .fetch_add(1, Ordering::Relaxed);
                    tracing::warn!(
                        channel = %message.channel,
                        error = %detail,
                        "Redis invalidation publish failed"
                    );
                    Err(CacheInvalidationError::SharedTransport {
                        local_subscribers,
                        detail: detail.to_string(),
                    })
                }
            };
        }

        if self.target.redis_required() {
            self.stats
                .redis_publish_failure_total
                .fetch_add(1, Ordering::Relaxed);
            return Err(CacheInvalidationError::SharedTransport {
                local_subscribers,
                detail: "Redis invalidation client unavailable".to_string(),
            });
        }

        Ok(CacheInvalidationOutcome {
            local_subscribers,
            redis_published: false,
        })
    }

    #[cfg(feature = "redis-cache")]
    async fn publish_connection_manager(
        &self,
        client: &redis::Client,
    ) -> Result<redis::aio::ConnectionManager, CacheBackendOperationError> {
        let mut state = self.publish_manager.lock().await;
        if let Some(manager) = state.as_ref() {
            return Ok(manager.clone());
        }
        let manager = redis_with_timeout(
            "Redis invalidation publish connection",
            client.get_connection_manager(),
        )
        .await?;
        *state = Some(manager.clone());
        Ok(manager)
    }

    #[cfg(feature = "redis-cache")]
    async fn publish_shared(
        &self,
        client: &redis::Client,
        message: &CacheInvalidationMessage,
    ) -> Result<(), CacheInvalidationTransportError> {
        let mut manager = self.publish_connection_manager(client).await?;
        let published = publish_redis_invalidation_message(&mut manager, message).await;

        match published {
            // A zero receiver count is a successful publish: no peer happens to be subscribed.
            Ok(_receivers) => Ok(()),
            Err(detail) => {
                // Drop the broken connection so the next publish can reconnect instead of reusing it.
                *self.publish_manager.lock().await = None;
                Err(CacheInvalidationTransportError::Operation(detail))
            }
        }
    }
}

// Shared wire operations for serving transport and isolated candidate probes.
#[cfg(feature = "redis-cache")]
async fn open_redis_invalidation_subscription(
    client: &redis::Client,
    channel: &str,
) -> Result<redis::aio::PubSub, CacheBackendOperationError> {
    let mut pubsub = redis_with_timeout(
        "Redis invalidation pub/sub connection",
        client.get_async_pubsub(),
    )
    .await?;
    redis_with_timeout("Redis invalidation subscribe", pubsub.subscribe(channel)).await?;
    Ok(pubsub)
}

#[cfg(feature = "redis-cache")]
async fn publish_redis_invalidation_message(
    manager: &mut redis::aio::ConnectionManager,
    message: &CacheInvalidationMessage,
) -> Result<i64, CacheBackendOperationError> {
    redis_with_timeout(
        "Redis invalidation PUBLISH",
        redis::cmd("PUBLISH")
            .arg(&message.channel)
            .arg(&message.key)
            .query_async::<i64>(manager),
    )
    .await
}

/// Probe without the active local bus, metrics, owner callbacks, or publication
/// to real application channels. Dropping the future drops its subscriptions;
/// no listener task is spawned.
#[cfg(feature = "redis-cache")]
pub(crate) async fn verify_candidate_invalidation_transport(
    client: &redis::Client,
    declared_channels: &[&str],
) -> rustok_core::Result<usize> {
    use futures_util::StreamExt;
    use rustok_core::Error;

    if declared_channels.len() > crate::DEFAULT_MAX_TRACKED_INVALIDATION_CHANNELS {
        return Err(Error::Cache(
            "candidate invalidation channel inventory exceeds capacity".into(),
        ));
    }
    let mut channels = declared_channels.to_vec();
    channels.sort_unstable();
    channels.dedup();
    for channel in &channels {
        CacheInvalidationMessage::try_new(*channel, "subscription-probe")
            .map_err(|_| Error::Cache("invalid candidate application channel".into()))?;
    }

    // Verify exact SUBSCRIBE authorization, never publish a sentinel there.
    for channel in &channels {
        let subscription = open_redis_invalidation_subscription(client, channel)
            .await
            .map_err(|_| Error::Cache("candidate application subscription failed".into()))?;
        drop(subscription);
    }

    // A dedicated random channel verifies both directions without affecting
    // an application consumer or its generation.
    let channel = format!(
        "rustok-cache:activation-probe:{}",
        uuid::Uuid::new_v4().simple()
    );
    let key = uuid::Uuid::new_v4().simple().to_string();
    let message = CacheInvalidationMessage::try_new(channel, key)
        .map_err(|_| Error::Cache("invalid candidate transport probe".into()))?;
    let mut pubsub = open_redis_invalidation_subscription(client, &message.channel)
        .await
        .map_err(|_| Error::Cache("candidate probe subscription failed".into()))?;
    let mut manager = redis_with_timeout(
        "Redis invalidation publish connection",
        client.get_connection_manager(),
    )
    .await
    .map_err(|_| Error::Cache("candidate publish connection failed".into()))?;
    let receivers = publish_redis_invalidation_message(&mut manager, &message)
        .await
        .map_err(|_| Error::Cache("candidate transport publish failed".into()))?;
    if receivers <= 0 {
        return Err(Error::Cache(
            "candidate transport did not reach a subscriber".into(),
        ));
    }
    let mut messages = pubsub.on_message();
    let received = tokio::time::timeout(CACHE_REDIS_OPERATION_TIMEOUT, messages.next())
        .await
        .map_err(|_| Error::Cache("candidate transport delivery timed out".into()))?
        .ok_or_else(|| Error::Cache("candidate transport subscription closed".into()))?;
    let payload: String = received
        .get_payload()
        .map_err(|_| Error::Cache("candidate transport payload was invalid".into()))?;
    if received.get_channel_name() != message.channel.as_str() || payload != message.key {
        return Err(Error::Cache(
            "candidate transport probe did not round trip".into(),
        ));
    }
    Ok(channels.len())
}

/// Failure of the cache invalidation fan-out.
///
/// Both variants reach the caller instead of being reduced to a best-effort counter, because a lost
/// invalidation means another process may keep serving a stale entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CacheInvalidationError {
    /// The message violated the transport contract and was not published anywhere.
    InvalidMessage(CacheInvalidationMessageError),
    /// Redis is configured but the shared publish failed after local delivery was attempted.
    SharedTransport {
        local_subscribers: usize,
        detail: String,
    },
}

impl std::fmt::Display for CacheInvalidationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidMessage(error) => write!(formatter, "invalid cache invalidation: {error}"),
            Self::SharedTransport {
                local_subscribers,
                detail,
            } => write!(
                formatter,
                "cache invalidation reached {local_subscribers} local subscriber(s) but failed on the shared transport: {detail}"
            ),
        }
    }
}

impl std::error::Error for CacheInvalidationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidMessage(error) => Some(error),
            Self::SharedTransport { .. } => None,
        }
    }
}

pub struct LocalCacheInvalidationSubscription {
    channel: String,
    receiver: Option<broadcast::Receiver<CacheInvalidationMessage>>,
    // A listener never keeps the service or its channel senders alive.
    channels: Weak<LocalInvalidationChannels>,
}

impl Drop for LocalCacheInvalidationSubscription {
    fn drop(&mut self) {
        if let Some(channels) = self.channels.upgrade() {
            let mut channels = channels
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // Deregister under the same gate as subscribe/publish. This prevents
            // two simultaneous drops from leaving a sender with no receivers.
            drop(self.receiver.take());
            if channels
                .get(&self.channel)
                .is_some_and(|sender| sender.receiver_count() == 0)
            {
                drop(channels.remove(&self.channel));
            }
        }
    }
}

impl LocalCacheInvalidationSubscription {
    pub fn channel(&self) -> &str {
        &self.channel
    }

    /// Receive the next message for this channel.
    ///
    /// `RecvError::Lagged(n)` means this subscription fell behind the bounded local bus and `n`
    /// messages were dropped; the caller must not treat it as a transport hiccup. The documented
    /// contract is that a lagged consumer clears (or rebuilds) its owned namespace before resuming
    /// fast-path processing, because an unknown number of invalidations for it were lost.
    pub async fn recv(&mut self) -> Result<CacheInvalidationMessage, broadcast::error::RecvError> {
        self.receiver
            .as_mut()
            .expect("a live subscription owns its receiver")
            .recv()
            .await
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CacheLoadSource {
    Hit,
    Filled,
    Coalesced,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheLoadResult {
    pub value: Vec<u8>,
    pub source: CacheLoadSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CacheLoadKey {
    backend_id: usize,
    key: String,
}

impl CacheLoadKey {
    fn new(backend: &Arc<dyn CacheBackend>, key: &str) -> Self {
        Self {
            backend_id: Arc::as_ptr(backend) as *const () as usize,
            key: key.to_string(),
        }
    }
}

type CacheLoadGateMap = HashMap<CacheLoadKey, Arc<AsyncMutex<()>>>;

struct CacheLoadCoordinator {
    locks: Arc<StdMutex<CacheLoadGateMap>>,
    max_in_flight: usize,
}

impl Default for CacheLoadCoordinator {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_IN_FLIGHT_CACHE_LOADS)
    }
}

impl CacheLoadCoordinator {
    fn new(max_in_flight: usize) -> Self {
        assert!(max_in_flight > 0, "cache load capacity must be positive");
        Self {
            locks: Arc::new(StdMutex::new(HashMap::new())),
            max_in_flight,
        }
    }

    async fn load_or_fill<F, Fut>(
        &self,
        backend: Arc<dyn CacheBackend>,
        key: String,
        ttl: Option<Duration>,
        loader: F,
    ) -> rustok_core::Result<CacheLoadResult>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = rustok_core::Result<Vec<u8>>>,
    {
        if let Some(value) = backend.get(&key).await? {
            return Ok(CacheLoadResult {
                value,
                source: CacheLoadSource::Hit,
            });
        }

        let lease = self.gate_for(CacheLoadKey::new(&backend, &key))?;
        let _guard = lease.gate.lock().await;

        if let Some(value) = backend.get(&key).await? {
            return Ok(CacheLoadResult {
                value,
                source: CacheLoadSource::Coalesced,
            });
        }

        let epoch = backend.write_epoch();
        let value = loader().await?;
        backend.set_at_epoch(epoch, key, value.clone(), ttl).await?;

        Ok(CacheLoadResult {
            value,
            source: CacheLoadSource::Filled,
        })
    }

    fn gate_for(&self, key: CacheLoadKey) -> rustok_core::Result<CacheLoadGateLease> {
        let mut locks = self
            .locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let gate = if let Some(current) = locks.get(&key) {
            Arc::clone(current)
        } else {
            if locks.len() >= self.max_in_flight {
                return Err(rustok_core::Error::Cache(format!(
                    "cache load coordinator saturated at {} unique in-flight keys",
                    self.max_in_flight
                )));
            }
            let gate = Arc::new(AsyncMutex::new(()));
            locks.insert(key.clone(), Arc::clone(&gate));
            gate
        };
        Ok(CacheLoadGateLease {
            key,
            gate,
            locks: Arc::clone(&self.locks),
        })
    }

    fn in_flight(&self) -> usize {
        self.locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }
}

struct CacheLoadGateLease {
    key: CacheLoadKey,
    gate: Arc<AsyncMutex<()>>,
    locks: Arc<StdMutex<CacheLoadGateMap>>,
}

impl Drop for CacheLoadGateLease {
    fn drop(&mut self) {
        let mut locks = self
            .locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if locks.get(&self.key).is_some_and(|current| {
            Arc::ptr_eq(current, &self.gate) && Arc::strong_count(current) <= 2
        }) {
            locks.remove(&self.key);
        }
    }
}

fn validate_cache_load_key(key: &str) -> rustok_core::Result<()> {
    if key.trim().is_empty() {
        return Err(rustok_core::Error::Cache(
            "cache load key must not be empty".to_string(),
        ));
    }
    if key.len() > MAX_CACHE_LOAD_KEY_BYTES {
        return Err(rustok_core::Error::Cache(format!(
            "cache load key is {} bytes; maximum is {}",
            key.len(),
            MAX_CACHE_LOAD_KEY_BYTES
        )));
    }
    Ok(())
}

/// Compatibility series emitted before the Cache runtime is registered.
/// Keep backend-specific metric names inside the owner even without a service.
pub fn format_unavailable_cache_service_prometheus_metrics() -> String {
    "rustok_cache_redis_configured 0\n\
rustok_cache_redis_healthy 0\n\
rustok_cache_metrics_enabled 0\n\
rustok_cache_in_flight_loads 0\n"
        .to_string()
}

pub fn format_cache_service_prometheus_metrics(
    report: &CacheHealthReport,
    in_flight_loads: usize,
    invalidation_stats: &CacheInvalidationStats,
    invalid_backend_configurations: u64,
) -> String {
    format!(
        "rustok_cache_redis_configured {redis_configured}\n\
rustok_cache_redis_healthy {redis_healthy}\n\
rustok_cache_metrics_enabled {metrics_enabled}\n\
rustok_cache_in_flight_loads {in_flight_loads}\n\
rustok_cache_invalid_backend_configuration_total {invalid_backend_configurations}\n\
rustok_cache_invalidation_local_published_total {local_published_total}\n\
rustok_cache_invalidation_redis_publish_success_total {redis_publish_success_total}\n\
rustok_cache_invalidation_redis_publish_failure_total {redis_publish_failure_total}\n\
rustok_cache_invalidation_rejected_total {rejected_total}\n",
        redis_configured = if report.redis_configured { 1 } else { 0 },
        redis_healthy = if report.redis_healthy { 1 } else { 0 },
        metrics_enabled = if report.metrics_enabled { 1 } else { 0 },
        local_published_total = invalidation_stats.local_published_total,
        redis_publish_success_total = invalidation_stats.redis_publish_success_total,
        redis_publish_failure_total = invalidation_stats.redis_publish_failure_total,
        rejected_total = invalidation_stats.rejected_total,
    )
}

#[derive(Debug, Clone)]
pub struct CacheHealthReport {
    pub redis_configured: bool,
    /// Pure transport reachability: Redis answered `PONG` (always `false` when none is configured).
    pub redis_healthy: bool,
    /// Why this report is not healthy: transport, lifecycle or recovery.
    pub redis_error: Option<String>,
    pub metrics_enabled: bool,
    #[cfg(feature = "redis-cache")]
    pub redis_circuit_breaker_failure_threshold: u32,
    /// Backend generations that still need a trusted shared snapshot.
    pub redis_recovery_pending: usize,
    /// Why generation/local-state recovery failed even though Redis answered.
    pub redis_recovery_error: Option<String>,
}

impl CacheHealthReport {
    /// Stable operator-facing backend label. A configured but failed shared
    /// backend must retain its identity rather than appear to be memory-only.
    pub fn backend_name(&self) -> &'static str {
        if self.redis_configured {
            "redis"
        } else {
            "in-memory"
        }
    }

    /// Transport view: is the configured cache backend reachable at all?
    pub fn is_connected(&self) -> bool {
        !self.redis_configured || self.redis_healthy
    }

    /// Readiness view.
    ///
    /// The same predicate as [`crate::RedisCacheStatus::is_healthy`]: a configured Redis must be
    /// reachable **and** fully recovered. Reporting connectivity alone made the HTTP readiness
    /// probe disagree with `CacheModule::health()` about the same process — a recovery backlog read
    /// as "healthy" here and "unhealthy" there.
    pub fn is_healthy(&self) -> bool {
        self.is_connected()
            && self.redis_recovery_error.is_none()
            && self.redis_recovery_pending == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_cache_ports::{CacheCompareAndSetOutcome, CacheStats};
    use std::sync::atomic::AtomicUsize;
    use tokio::sync::{Barrier, oneshot};

    #[test]
    fn readiness_requires_recovery_while_connectivity_does_not() {
        let connectivity_only = CacheHealthReport {
            redis_configured: true,
            redis_healthy: true,
            redis_error: Some("local fallback reconciliation failed".to_string()),
            metrics_enabled: true,
            #[cfg(feature = "redis-cache")]
            redis_circuit_breaker_failure_threshold: 5,
            redis_recovery_pending: 2,
            redis_recovery_error: Some("generation snapshot pending".to_string()),
        };

        assert!(
            connectivity_only.is_connected(),
            "Redis answered, so the transport view must stay healthy"
        );
        assert!(
            !connectivity_only.is_healthy(),
            "a recovery backlog must not read as healthy while CacheModule::health() says otherwise"
        );

        let recovered = CacheHealthReport {
            redis_recovery_pending: 0,
            redis_recovery_error: None,
            redis_error: None,
            ..connectivity_only.clone()
        };
        assert!(recovered.is_healthy());
        assert_eq!(recovered.backend_name(), "redis");
        assert_eq!(connectivity_only.backend_name(), "redis");

        let memory_only = CacheHealthReport {
            redis_configured: false,
            redis_healthy: false,
            redis_error: None,
            metrics_enabled: false,
            #[cfg(feature = "redis-cache")]
            redis_circuit_breaker_failure_threshold: 5,
            redis_recovery_pending: 0,
            redis_recovery_error: None,
        };
        assert!(memory_only.is_connected());
        assert!(memory_only.is_healthy());
        assert_eq!(memory_only.backend_name(), "in-memory");
        let unavailable = format_unavailable_cache_service_prometheus_metrics();
        for series in [
            "rustok_cache_redis_configured 0",
            "rustok_cache_redis_healthy 0",
            "rustok_cache_metrics_enabled 0",
            "rustok_cache_in_flight_loads 0",
        ] {
            assert!(unavailable.lines().any(|line| line == series));
        }
    }

    struct FailingInvalidationBackend;

    #[async_trait::async_trait]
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
    async fn instrumented_backend_tracks_hits_misses_and_invalidations() {
        let service = CacheService::from_url(None);
        let backend = service.memory_backend(Duration::from_secs(60), 16);

        assert!(backend.get("missing").await.unwrap().is_none());
        backend
            .set("present".to_string(), b"value".to_vec())
            .await
            .unwrap();
        assert_eq!(
            backend.get("present").await.unwrap(),
            Some(b"value".to_vec())
        );
        backend.invalidate("present").await.unwrap();

        let stats = backend.stats();
        assert_eq!(stats.misses, 1);
        assert_eq!(stats.hits, 1);
        assert_eq!(stats.evictions, 1);
        assert_eq!(stats.entries, 0);
    }

    #[tokio::test]
    async fn instrumented_backend_counts_only_successful_invalidations() {
        let backend = InstrumentedCacheBackend::new(
            "failing-invalidation",
            Arc::new(FailingInvalidationBackend),
        );

        assert!(backend.invalidate("key").await.is_err());
        assert_eq!(backend.stats().evictions, 0);
    }

    #[tokio::test]
    async fn instrumented_memory_backend_delegates_atomic_cas() {
        let service = CacheService::from_url(None);
        let backend = service.memory_backend(Duration::from_secs(60), 16);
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
    async fn load_or_fill_coalesces_concurrent_misses() {
        let service = CacheService::from_url(None);
        let backend = service.memory_backend(Duration::from_secs(60), 16);
        let calls = Arc::new(AtomicUsize::new(0));

        let first = {
            let service = service.clone();
            let backend = Arc::clone(&backend);
            let calls = Arc::clone(&calls);
            tokio::spawn(async move {
                service
                    .load_or_fill(backend, "shared", None, move || async move {
                        calls.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(25)).await;
                        Ok(b"filled".to_vec())
                    })
                    .await
                    .unwrap()
            })
        };

        tokio::time::sleep(Duration::from_millis(1)).await;

        let second = {
            let service = service.clone();
            let backend = Arc::clone(&backend);
            let calls = Arc::clone(&calls);
            tokio::spawn(async move {
                service
                    .load_or_fill(backend, "shared", None, move || async move {
                        calls.fetch_add(1, Ordering::SeqCst);
                        Ok(b"duplicate".to_vec())
                    })
                    .await
                    .unwrap()
            })
        };

        let first = first.await.unwrap();
        let second = second.await.unwrap();

        assert_eq!(first.value, b"filled".to_vec());
        assert_eq!(second.value, b"filled".to_vec());
        assert_eq!(first.source, CacheLoadSource::Filled);
        assert_eq!(second.source, CacheLoadSource::Coalesced);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(service.in_flight_loads().await, 0);
    }

    #[tokio::test]
    async fn load_or_fill_rejects_value_loaded_before_generation_rotation() {
        let service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
        let prefix = format!("load-epoch-{}", uuid::Uuid::new_v4());
        let backend = service.backend(&prefix, Duration::from_secs(60), 8).await;
        let result = service
            .load_or_fill(Arc::clone(&backend), "key", None, || async {
                crate::observe_cache_backend_generation(&prefix, 1).unwrap();
                Ok(b"stale".to_vec())
            })
            .await;
        assert!(result.is_err());
        assert_eq!(backend.get("key").await.unwrap(), None);
        assert_eq!(service.in_flight_loads().await, 0);
    }

    #[tokio::test]
    async fn load_or_fill_rejects_empty_and_oversized_keys_before_loader() {
        let service = CacheService::from_url(None);
        let backend = service.memory_backend(Duration::from_secs(60), 16);
        let calls = Arc::new(AtomicUsize::new(0));

        for key in ["".to_string(), "x".repeat(MAX_CACHE_LOAD_KEY_BYTES + 1)] {
            let calls = Arc::clone(&calls);
            let error = service
                .load_or_fill(Arc::clone(&backend), key, None, move || async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(b"unexpected".to_vec())
                })
                .await
                .unwrap_err();
            assert!(matches!(error, rustok_core::Error::Cache(_)));
        }

        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn unique_in_flight_loads_are_bounded_without_breaking_same_key_coalescing() {
        let coordinator = Arc::new(CacheLoadCoordinator::new(1));
        let backend = CacheService::from_url(None).memory_backend(Duration::from_secs(60), 16);
        let (started_tx, started_rx) = oneshot::channel();

        let first = {
            let coordinator = Arc::clone(&coordinator);
            let backend = Arc::clone(&backend);
            tokio::spawn(async move {
                coordinator
                    .load_or_fill(backend, "first".to_string(), None, move || async move {
                        started_tx.send(()).expect("started receiver dropped");
                        std::future::pending::<rustok_core::Result<Vec<u8>>>().await
                    })
                    .await
            })
        };

        started_rx.await.unwrap();
        let error = coordinator
            .load_or_fill(backend, "second".to_string(), None, || async {
                Ok(b"unexpected".to_vec())
            })
            .await
            .unwrap_err();
        assert!(error.to_string().contains("saturated"));

        first.abort();
        drop(first.await);
        tokio::task::yield_now().await;
        assert_eq!(coordinator.in_flight(), 0);
    }

    #[tokio::test]
    async fn identical_keys_on_different_backends_do_not_block_each_other() {
        let service = CacheService::from_url(None);
        let first_backend = service.memory_backend(Duration::from_secs(60), 16);
        let second_backend = service.memory_backend(Duration::from_secs(60), 16);
        let barrier = Arc::new(Barrier::new(2));

        let first = {
            let service = service.clone();
            let barrier = Arc::clone(&barrier);
            tokio::spawn(async move {
                service
                    .load_or_fill(first_backend, "shared", None, move || async move {
                        barrier.wait().await;
                        Ok(b"first".to_vec())
                    })
                    .await
                    .unwrap()
            })
        };
        let second = {
            let service = service.clone();
            let barrier = Arc::clone(&barrier);
            tokio::spawn(async move {
                service
                    .load_or_fill(second_backend, "shared", None, move || async move {
                        barrier.wait().await;
                        Ok(b"second".to_vec())
                    })
                    .await
                    .unwrap()
            })
        };

        let (first, second) = tokio::time::timeout(Duration::from_secs(1), async {
            tokio::join!(first, second)
        })
        .await
        .expect("different cache backends should load concurrently");

        assert_eq!(first.unwrap().value, b"first".to_vec());
        assert_eq!(second.unwrap().value, b"second".to_vec());
        assert_eq!(service.in_flight_loads().await, 0);
    }

    #[tokio::test]
    async fn cancelled_loader_releases_its_gate() {
        let service = CacheService::from_url(None);
        let backend = service.memory_backend(Duration::from_secs(60), 16);
        let (started_tx, started_rx) = oneshot::channel();

        let task = {
            let service = service.clone();
            tokio::spawn(async move {
                drop(
                    service
                        .load_or_fill(backend, "cancelled", None, move || async move {
                            started_tx.send(()).expect("started receiver dropped");
                            std::future::pending::<rustok_core::Result<Vec<u8>>>().await
                        })
                        .await,
                );
            })
        };

        started_rx.await.unwrap();
        assert_eq!(service.in_flight_loads().await, 1);
        task.abort();
        drop(task.await);
        tokio::task::yield_now().await;

        assert_eq!(service.in_flight_loads().await, 0);
    }

    #[tokio::test]
    async fn load_or_fill_reports_existing_hit_without_loader() {
        let service = CacheService::from_url(None);
        let backend = service.memory_backend(Duration::from_secs(60), 16);
        backend
            .set("cached".to_string(), b"ready".to_vec())
            .await
            .unwrap();

        let result = service
            .load_or_fill(Arc::clone(&backend), "cached", None, || async {
                Ok(b"should-not-run".to_vec())
            })
            .await
            .unwrap();

        assert_eq!(result.value, b"ready".to_vec());
        assert_eq!(result.source, CacheLoadSource::Hit);
    }

    #[tokio::test]
    async fn invalidation_service_notifies_local_subscribers_without_redis() {
        let service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
        let mut subscriber = service.invalidations().subscribe_local();

        let outcome = service
            .publish_invalidation(CacheInvalidationMessage::new("cache.test", "key-1"))
            .await
            .unwrap();
        let message = subscriber.recv().await.unwrap();

        assert_eq!(message.channel, "cache.test");
        assert_eq!(message.key, "key-1");
        assert_eq!(outcome.local_subscribers, 1);
        assert!(!outcome.redis_published);
    }

    #[tokio::test]
    async fn explicit_redis_without_target_stays_unavailable_instead_of_becoming_memory() {
        // Inject the already resolved target to avoid modifying global environment.
        let service = CacheService::from_resolved_mode(
            CacheDeploymentMode::Redis,
            None,
            CacheDeploymentSource::Configuration,
            CacheBackendOptions::default(),
        );
        assert!(service.redis_url().is_none());
        assert!(service.redis_configuration_present());
        assert!(!service.redis_client_initialized());
        let status = service.redis_status().await;
        assert!(status.is_degraded());
        assert!(
            status
                .last_error
                .unwrap()
                .contains("requires a configured target")
        );
        assert_eq!(
            service.settings_projection().mode,
            crate::DEFAULT_REDIS_MODE
        );
        assert!(service.settings_projection().redis_host.is_empty());
        assert!(
            service
                .namespace_generations()
                .bump("required")
                .await
                .is_err()
        );
        assert!(matches!(
            service
                .publish_invalidation(CacheInvalidationMessage::new("cache.test", "key"))
                .await,
            Err(CacheInvalidationError::SharedTransport { .. })
        ));
    }

    #[tokio::test]
    async fn configured_but_uninitialized_redis_invalidation_is_not_local_success() {
        let service =
            CacheService::from_mode(CacheDeploymentMode::Redis, Some("://invalid-target"));
        let mut subscriber = service.invalidations().subscribe_local();
        let result = service
            .invalidations()
            .publish(CacheInvalidationMessage::new("cache.test", "key-1"))
            .await;
        assert!(matches!(
            result,
            Err(CacheInvalidationError::SharedTransport {
                local_subscribers: 1,
                ..
            })
        ));
        assert_eq!(subscriber.recv().await.unwrap().key, "key-1");
        assert_eq!(
            service.invalidations().stats().redis_publish_failure_total,
            1
        );
        assert_eq!(
            service.settings_projection().mode,
            crate::DEFAULT_REDIS_MODE
        );
    }

    #[tokio::test]
    async fn load_or_fill_rejects_a_zero_ttl_instead_of_reporting_an_unsaved_fill() {
        let service = CacheService::from_url(None);
        let backend = service.memory_backend(Duration::from_secs(60), 16);
        let calls = Arc::new(AtomicUsize::new(0));
        let loader_calls = Arc::clone(&calls);

        let error = service
            .load_or_fill(
                Arc::clone(&backend),
                "zero-ttl",
                Some(Duration::ZERO),
                move || async move {
                    loader_calls.fetch_add(1, Ordering::SeqCst);
                    Ok(b"value".to_vec())
                },
            )
            .await
            .unwrap_err();

        assert!(error.to_string().contains("TTL must be greater than zero"));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(backend.get("zero-ttl").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn degenerate_backend_configuration_is_counted_and_floored() {
        let service = CacheService::from_url(None);

        let (ttl, capacity) = service.validated_backend_configuration("test", Duration::ZERO, 0);
        assert_eq!(ttl, MIN_CACHE_BACKEND_TTL);
        assert_eq!(capacity, 1);
        assert_eq!(service.invalid_backend_configuration_total(), 1);

        let (ttl, capacity) =
            service.validated_backend_configuration("test", Duration::from_secs(5), 8);
        assert_eq!(ttl, Duration::from_secs(5));
        assert_eq!(capacity, 8);
        assert_eq!(service.invalid_backend_configuration_total(), 1);

        assert!(
            service
                .prometheus_metrics()
                .await
                .contains("rustok_cache_invalid_backend_configuration_total 1")
        );
    }

    #[tokio::test]
    async fn concurrent_factory_calls_build_each_backend_configuration_once() {
        let service = CacheService::from_url(None);
        let barrier = Arc::new(Barrier::new(4));

        let mut tasks = Vec::new();
        for _ in 0..4 {
            let service = service.clone();
            let barrier = Arc::clone(&barrier);
            tasks.push(tokio::spawn(async move {
                barrier.wait().await;
                service
                    .backend_shared_client("shared-single-flight", Duration::from_secs(30), 8)
                    .await
            }));
        }

        let mut backends = Vec::new();
        for task in tasks {
            backends.push(task.await.unwrap());
        }

        assert!(
            backends
                .iter()
                .all(|backend| Arc::ptr_eq(backend, &backends[0])),
            "concurrent factory calls must share one backend instance"
        );
        assert_eq!(service.shared_backend_construction_count(), 1);
        assert_eq!(service.shared_backend_registry_len(), 1);
    }

    #[cfg(feature = "redis-cache")]
    #[tokio::test]
    async fn shared_backend_identity_includes_the_circuit_breaker_policy() {
        // The breaker policy shapes the instance, so two callers that ask for different policies
        // must not be served the same backend.
        let service = CacheService::from_url(None);
        let default_options = CacheBackendOptions::default();
        let stricter = CacheBackendOptions {
            redis_circuit_breaker: CircuitBreakerConfig {
                failure_threshold: 1,
                ..CircuitBreakerConfig::default()
            },
            ..CacheBackendOptions::default()
        };

        let first = service
            .backend_shared_client_with_options(
                "shared-breaker-key",
                Duration::from_secs(30),
                8,
                default_options.clone(),
            )
            .await;
        let same = service
            .backend_shared_client_with_options(
                "shared-breaker-key",
                Duration::from_secs(30),
                8,
                default_options,
            )
            .await;
        let different = service
            .backend_shared_client_with_options(
                "shared-breaker-key",
                Duration::from_secs(30),
                8,
                stricter,
            )
            .await;

        assert!(
            Arc::ptr_eq(&first, &same),
            "the same options must reuse one backend instance"
        );
        assert!(
            !Arc::ptr_eq(&first, &different),
            "a different breaker policy must produce a different backend"
        );
        assert_eq!(service.shared_backend_construction_count(), 2);
    }

    #[tokio::test]
    async fn clearing_shared_backends_preserves_live_identity() {
        let service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
        let backend = service
            .backend_shared_client("shared-clear", Duration::from_secs(30), 8)
            .await;
        assert_eq!(service.shared_backend_registry_len(), 1);

        service.clear_shared_backends();
        assert_eq!(service.shared_backend_registry_len(), 1);
        let same = service
            .backend_shared_client("shared-clear", Duration::from_secs(30), 8)
            .await;
        assert!(Arc::ptr_eq(&backend, &same));
        drop(same);
        drop(backend);
        service.clear_shared_backends();
        assert_eq!(service.shared_backend_registry_len(), 0);

        let rebuilt = service
            .backend_shared_client("shared-clear", Duration::from_secs(30), 8)
            .await;
        assert_eq!(rebuilt.stats().entries, 0);
        assert_eq!(service.shared_backend_construction_count(), 2);
    }

    #[tokio::test]
    async fn retirement_closes_retained_handles_and_preserves_invalidation_identity() {
        let service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
        let clone = service.clone();
        let ttl = Duration::from_secs(30);
        let prefix = format!("retire-{}", uuid::Uuid::new_v4());
        let backend = service.backend(&prefix, ttl, 8).await;
        let weighted = clone.backend_weighted(&prefix, ttl, 1024).await;
        let epoch = backend.write_epoch();
        assert!(epoch.is_some());
        backend.set("key".into(), b"value".to_vec()).await.unwrap();
        let bus = service.invalidations().subscribe_local();
        let local = service.memory_backend(ttl, 8);

        clone.retire_value_backends();
        service.retire_value_backends();
        assert!(service.value_backends_retired());
        assert_eq!(service.shared_backend_registry_len(), 0);
        assert!(backend.get("key").await.is_err());
        assert!(weighted.health().await.is_err());
        assert!(
            backend
                .set_at_epoch(epoch, "key".into(), vec![], None)
                .await
                .is_err()
        );
        assert!(
            backend
                .compare_and_set_at_epoch(epoch, "key", b"value", vec![], None)
                .await
                .is_err()
        );
        assert!(backend.invalidate("key").await.is_err());
        assert!(service.reconcile_local_state().await.is_err());
        assert!(
            service
                .backend(&prefix, ttl, 8)
                .await
                .health()
                .await
                .is_err()
        );
        assert!(bus.same_channel(&clone.invalidations().subscribe_local()));
        local.set("key".into(), vec![1]).await.unwrap();
        assert_eq!(local.get("key").await.unwrap(), Some(vec![1]));
    }

    #[tokio::test]
    async fn in_flight_construction_cannot_publish_after_retirement() {
        let service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
        let clone = service.clone();
        let key = SharedBackendKey {
            prefix: "retired-construction".to_string(),
            ttl: Duration::from_secs(30),
            max_capacity: 8,
            weighted: false,
            metrics_enabled: true,
            #[cfg(feature = "redis-cache")]
            redis_circuit_breaker: CircuitBreakerConfig::default(),
        };
        let (started_tx, started_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let construction = tokio::spawn(async move {
            clone
                .shared_backend_slot(key, || async {
                    started_tx
                        .send(())
                        .expect("construction starts before retirement");
                    release_rx.await.unwrap();
                    Arc::new(InMemoryCacheBackend::new(Duration::from_secs(30), 8))
                        as Arc<dyn CacheBackend>
                })
                .await
        });
        started_rx.await.unwrap();
        service.retire_value_backends();
        assert!(
            tokio::time::timeout(
                Duration::from_millis(10),
                service.wait_for_retired_value_backends(),
            )
            .await
            .is_err()
        );
        release_tx.send(()).unwrap();
        service.wait_for_retired_value_backends().await.unwrap();
        assert!(construction.await.unwrap().health().await.is_err());
        assert_eq!(service.shared_backend_registry_len(), 0);
        assert_eq!(service.shared_backend_construction_count(), 0);
    }

    #[tokio::test]
    async fn reversible_barrier_preserves_retained_handles_and_waits_for_new_construction() {
        let service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
        let prefix = format!("rollback-{}", uuid::Uuid::new_v4());
        let ttl = Duration::from_secs(30);
        let handle = service.backend(&prefix, ttl, 8).await;
        handle.set("key".into(), vec![1]).await.unwrap();
        let epoch = handle.write_epoch();
        let barrier = service
            .quiesce_value_backends(Duration::from_secs(5))
            .await
            .unwrap();
        assert!(handle.get("key").await.is_err());
        let new_prefix = format!("{prefix}-new");
        let mut construction = Box::pin(service.backend(&new_prefix, ttl, 8));
        assert!(
            std::future::Future::poll(
                construction.as_mut(),
                &mut std::task::Context::from_waker(std::task::Waker::noop())
            )
            .is_pending()
        );
        assert_eq!(service.shared_backend_registry_len(), 1);
        assert!(Arc::ptr_eq(
            &handle,
            &service.backend(&prefix, ttl, 8).await
        ));
        drop(barrier);
        assert!(construction.await.health().await.is_ok());
        assert_eq!(handle.get("key").await.unwrap(), Some(vec![1]));
        assert_eq!(handle.write_epoch(), epoch);
        assert_eq!(service.shared_backend_registry_len(), 2);
    }

    #[tokio::test]
    async fn invalidation_waits_for_rollback_instead_of_leaving_old_bytes() {
        let service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
        let prefix = format!("rollback-invalidate-{}", uuid::Uuid::new_v4());
        let handle = service.backend(&prefix, Duration::from_secs(30), 8).await;
        handle.set("key".into(), vec![1]).await.unwrap();
        let barrier = service
            .quiesce_value_backends(Duration::from_secs(5))
            .await
            .unwrap();
        let mut invalidation = Box::pin(handle.invalidate("key"));
        assert!(
            std::future::Future::poll(
                invalidation.as_mut(),
                &mut std::task::Context::from_waker(std::task::Waker::noop())
            )
            .is_pending()
        );
        drop(barrier);
        invalidation.await.unwrap();
        assert_eq!(handle.get("key").await.unwrap(), None);
    }

    #[tokio::test]
    async fn memory_activation_replaces_all_targets_and_fences_old_loads() {
        let service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
        let clone = service.clone();
        let prefix = format!("memory-activation-{}", uuid::Uuid::new_v4());
        let ttl = Duration::from_secs(30);
        let first = service.backend(&prefix, ttl, 8).await;
        let second = clone.backend_weighted(&prefix, ttl, 4096).await;
        let epoch = first.write_epoch().unwrap();
        let second_epoch = second.write_epoch().unwrap();
        first.set("key".into(), vec![1]).await.unwrap();
        second.set("key".into(), vec![2]).await.unwrap();
        let bus = service.invalidations().subscribe_local();
        let candidate = clone
            .prepare_value_backend_target(CacheDeploymentMode::Memory, None)
            .await
            .unwrap();
        let stale = service
            .prepare_value_backend_target(CacheDeploymentMode::Memory, None)
            .await
            .unwrap();
        let (started_tx, started_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let loading = {
            let service = clone.clone();
            let backend = first.clone();
            tokio::spawn(async move {
                service
                    .load_or_fill(backend, "miss", None, || async {
                        started_tx.send(()).unwrap();
                        release_rx.await.unwrap();
                        Ok(vec![3])
                    })
                    .await
            })
        };
        started_rx.await.unwrap();
        assert_eq!(
            service
                .activate_memory_value_backend_target(candidate, Duration::from_secs(5))
                .await
                .unwrap(),
            2
        );
        assert!(Arc::ptr_eq(&first, &clone.backend(&prefix, ttl, 8).await));
        assert!(Arc::ptr_eq(
            &second,
            &clone.backend_weighted(&prefix, ttl, 4096).await
        ));
        assert!(bus.same_channel(&clone.invalidations().subscribe_local()));
        assert_eq!(first.get("key").await.unwrap(), None);
        assert_eq!(second.get("key").await.unwrap(), None);
        assert_ne!(first.write_epoch().unwrap().activation, epoch.activation);
        assert_ne!(
            second.write_epoch().unwrap().activation,
            second_epoch.activation
        );
        first.set("key".into(), vec![1]).await.unwrap();
        assert_eq!(
            first
                .compare_and_set_at_epoch(Some(epoch), "key", &[1], vec![9], None)
                .await
                .unwrap(),
            CacheCompareAndSetOutcome::Mismatch
        );
        release_tx.send(()).unwrap();
        assert!(loading.await.unwrap().is_err());
        assert_eq!(first.get("miss").await.unwrap(), None);
        assert!(
            service
                .activate_memory_value_backend_target(stale, Duration::from_secs(5))
                .await
                .is_err()
        );
        assert_eq!(first.get("key").await.unwrap(), Some(vec![1]));
    }

    #[tokio::test]
    async fn memory_activation_failure_or_timeout_preserves_all_old_targets() {
        let service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
        let prefix = format!("failed-activation-{}", uuid::Uuid::new_v4());
        let ttl = Duration::from_secs(30);
        let handle = service.backend(&prefix, ttl, 8).await;
        handle.set("key".into(), vec![1]).await.unwrap();
        let epoch = handle.write_epoch();
        let candidate = service
            .prepare_value_backend_target(CacheDeploymentMode::Memory, None)
            .await
            .unwrap();
        let admission = service.value_backend_admission();
        let admitted = admission.admit().unwrap();
        assert!(
            service
                .activate_memory_value_backend_target(candidate, Duration::from_millis(1))
                .await
                .is_err()
        );
        drop(admitted);
        assert_eq!(handle.write_epoch(), epoch);
        assert_eq!(handle.get("key").await.unwrap(), Some(vec![1]));

        // The existing factory rejects an empty generation namespace. A
        // retained unhealthy target must prevent partial replacement.
        let unhealthy = service.backend("", ttl, 8).await;
        assert!(unhealthy.health().await.is_err());
        let candidate = service
            .prepare_value_backend_target(CacheDeploymentMode::Memory, None)
            .await
            .unwrap();
        assert!(
            service
                .activate_memory_value_backend_target(candidate, Duration::from_secs(5))
                .await
                .is_err()
        );
        assert_eq!(handle.write_epoch(), epoch);
        assert_eq!(handle.get("key").await.unwrap(), Some(vec![1]));
        drop(unhealthy);
        service.clear_shared_backends();
        let candidate = service
            .prepare_value_backend_target(CacheDeploymentMode::Memory, None)
            .await
            .unwrap();
        assert_eq!(
            service
                .activate_memory_value_backend_target(candidate, Duration::from_secs(5))
                .await
                .unwrap(),
            1
        );
        assert_eq!(handle.get("key").await.unwrap(), None);
    }

    #[tokio::test]
    async fn memory_activation_rejects_foreign_candidates_and_retired_runtime() {
        let service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
        let other = CacheService::from_mode(CacheDeploymentMode::Memory, None);
        let foreign = other
            .prepare_value_backend_target(CacheDeploymentMode::Memory, None)
            .await
            .unwrap();
        assert!(
            service
                .activate_memory_value_backend_target(foreign, Duration::from_secs(5))
                .await
                .is_err()
        );
        let candidate = service
            .prepare_value_backend_target(CacheDeploymentMode::Memory, None)
            .await
            .unwrap();
        service.retire_value_backends();
        assert!(
            service
                .activate_memory_value_backend_target(candidate, Duration::from_secs(5))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn invalidation_clones_share_the_resolved_target_without_fallback() {
        // No connection is needed: an explicitly required but missing Redis
        // target must remain unavailable to every clone, while local delivery
        // preserves the existing invalidation contract.
        let service = CacheService::from_resolved_mode(
            CacheDeploymentMode::Redis,
            None,
            CacheDeploymentSource::Configuration,
            CacheBackendOptions::default(),
        );
        let clone = service.clone();
        let bus = clone.invalidations();
        assert!(Arc::ptr_eq(service.resolved_target(), &bus.target));
        let mut local = service.invalidations().subscribe_local();
        let message = CacheInvalidationMessage::new("target.identity", "key");
        assert!(matches!(
            bus.publish(message.clone()).await,
            Err(CacheInvalidationError::SharedTransport { .. })
        ));
        assert_eq!(local.try_recv().unwrap(), message);
    }

    #[test]
    fn owner_candidate_declarations_are_shared_bounded_and_non_evictable() {
        let service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
        let bus = service.invalidations();
        bus.declare_candidate_channel("third-party.events").unwrap();
        let snapshot = bus.candidate_channel_snapshot().unwrap();
        let clone = service.clone().invalidations();
        clone
            .declare_candidate_channel("third-party.events")
            .unwrap();
        let receiver = clone.subscribe_local_channel("third-party.events");
        drop(receiver);
        bus.ensure_candidate_channel_snapshot(&snapshot).unwrap();
        // A plain observer is not an owner subscription requirement.
        let observer = bus.subscribe_local_channel("observer-only");
        assert_eq!(bus.candidate_channel_snapshot().unwrap(), snapshot);
        drop(observer);
        assert!(clone.declare_candidate_channel(" ").is_err());
        assert!(
            clone
                .declare_candidate_channel(&"x".repeat(MAX_CACHE_INVALIDATION_CHANNEL_BYTES + 1))
                .is_err()
        );
        for index in 1..crate::DEFAULT_MAX_TRACKED_INVALIDATION_CHANNELS {
            clone
                .declare_candidate_channel(&format!("owner.{index}"))
                .unwrap();
        }
        assert!(bus.ensure_candidate_channel_snapshot(&snapshot).is_err());
        assert!(clone.declare_candidate_channel("overflow").is_err());
        clone
            .declare_candidate_channel("third-party.events")
            .unwrap();
        let current = bus.candidate_channel_snapshot().unwrap();
        assert_eq!(
            current.len(),
            crate::DEFAULT_MAX_TRACKED_INVALIDATION_CHANNELS
        );
        assert!(
            current
                .iter()
                .any(|channel| channel == "third-party.events")
        );
        assert!(
            CacheService::from_mode(CacheDeploymentMode::Memory, None)
                .invalidations()
                .candidate_channel_snapshot()
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn legacy_invalid_declarations_cannot_produce_candidate_evidence() {
        let service = CacheService::from_mode_with_candidate_channels(
            CacheDeploymentMode::Memory,
            None,
            &["valid", " "],
        );
        assert!(
            service
                .prepare_value_backend_target(CacheDeploymentMode::Memory, None)
                .await
                .is_err()
        );
        assert!(
            service
                .invalidations()
                .publish(CacheInvalidationMessage::new("valid", "key"))
                .await
                .is_ok()
        );
    }

    #[cfg(feature = "redis-cache")]
    #[tokio::test]
    async fn shared_subscription_declares_before_attempting_a_connection() {
        let service = CacheService::from_resolved_mode(
            CacheDeploymentMode::Redis,
            None,
            CacheDeploymentSource::Configuration,
            CacheBackendOptions::default(),
        );
        let bus = service.invalidations();
        let result = bus
            .consume_subscription("external.owner", |_| async {})
            .await;
        assert!(matches!(
            result,
            Err(CacheInvalidationTransportError::NotConfigured)
        ));
        assert_eq!(
            bus.candidate_channel_snapshot().unwrap(),
            vec!["external.owner".to_owned()]
        );
    }

    #[tokio::test]
    async fn candidate_preparation_does_not_replace_serving_state() {
        let service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
        let prefix = format!("candidate-{}", uuid::Uuid::new_v4());
        let ttl = Duration::from_secs(30);
        let backend = service.backend(&prefix, ttl, 8).await;
        backend.set("key".into(), b"live".to_vec()).await.unwrap();
        let epoch = backend.write_epoch();
        let bus = service.invalidations().subscribe_local();
        let owner = service.generation_store_identity();

        let candidate = service
            .clone()
            .prepare_value_backend_target(CacheDeploymentMode::Memory, None)
            .await
            .unwrap();
        assert_eq!(candidate.deployment_mode(), CacheDeploymentMode::Memory);
        assert!(!candidate.redis_required());
        assert_eq!(candidate.redis_validation(), None);
        assert_eq!(service.deployment_mode(), CacheDeploymentMode::Memory);
        assert_eq!(service.shared_backend_registry_len(), 1);
        assert_eq!(service.shared_backend_construction_count(), 1);
        assert!(Arc::ptr_eq(
            &backend,
            &service.backend(&prefix, ttl, 8).await
        ));
        assert_eq!(backend.write_epoch(), epoch);
        assert_eq!(backend.get("key").await.unwrap(), Some(b"live".to_vec()));
        assert!(bus.same_channel(&service.invalidations().subscribe_local()));
        assert!(Arc::ptr_eq(&owner, &service.generation_store_identity()));
    }

    #[tokio::test]
    async fn candidate_preparation_rejects_ambiguous_invalid_and_retired_targets() {
        let service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
        let backend = service
            .backend("candidate-rejection", Duration::from_secs(30), 8)
            .await;
        backend.set("key".into(), b"live".to_vec()).await.unwrap();
        for (mode, url) in [
            (CacheDeploymentMode::Auto, None),
            (CacheDeploymentMode::Redis, None),
            (CacheDeploymentMode::Memory, Some("redis://localhost")),
            (
                CacheDeploymentMode::Redis,
                Some("http://user:secret@localhost"),
            ),
        ] {
            let result = service.prepare_value_backend_target(mode, url).await;
            let Err(error) = result else {
                panic!("invalid candidate accepted")
            };
            assert!(!error.to_string().contains("secret"));
        }

        let preparation = service.candidate_preparation.lock().await;
        assert!(
            service
                .clone()
                .prepare_value_backend_target(CacheDeploymentMode::Memory, None)
                .await
                .is_err()
        );
        drop(preparation);

        assert_eq!(backend.get("key").await.unwrap(), Some(b"live".to_vec()));
        service.retire_value_backends();
        assert!(
            service
                .prepare_value_backend_target(CacheDeploymentMode::Memory, None)
                .await
                .is_err()
        );
    }

    #[cfg(not(feature = "redis-cache"))]
    #[tokio::test]
    async fn candidate_redis_cannot_succeed_as_memory_without_feature() {
        let service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
        assert!(
            service
                .prepare_value_backend_target(
                    CacheDeploymentMode::Redis,
                    Some("redis://127.0.0.1:6379"),
                )
                .await
                .is_err()
        );
        assert_eq!(service.deployment_mode(), CacheDeploymentMode::Memory);
    }

    #[cfg(feature = "redis-cache")]
    #[tokio::test]
    async fn unreachable_redis_candidate_does_not_fall_back_to_memory() {
        let service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("redis://{}", listener.local_addr().unwrap());
        // The listener never responds to a Redis handshake.
        let result = service
            .prepare_value_backend_target(CacheDeploymentMode::Redis, Some(&url))
            .await;
        assert!(result.is_err());
        assert_eq!(service.deployment_mode(), CacheDeploymentMode::Memory);
        assert!(!service.redis_client_initialized());
        assert_eq!(service.shared_backend_registry_len(), 0);
    }

    #[tokio::test]
    async fn recreated_handle_rejects_epoch_from_previous_activation() {
        let service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
        let prefix = format!("activation-{}", uuid::Uuid::new_v4());
        let ttl = Duration::from_secs(30);
        let first = service.backend(&prefix, ttl, 8).await;
        let old_epoch = first.write_epoch().unwrap();
        drop(first);
        service.clear_shared_backends();
        let second = service.backend(&prefix, ttl, 8).await;
        let current_epoch = second.write_epoch().unwrap();
        assert_eq!(old_epoch.generation, current_epoch.generation);
        assert_ne!(old_epoch.activation, current_epoch.activation);
        second.set("key".into(), b"same".to_vec()).await.unwrap();
        assert!(
            second
                .set_at_epoch(Some(old_epoch), "key".into(), b"old".to_vec(), None)
                .await
                .is_err()
        );
        assert_eq!(
            second
                .compare_and_set_at_epoch(Some(old_epoch), "key", b"same", b"old".to_vec(), None)
                .await
                .unwrap(),
            rustok_cache_ports::CacheCompareAndSetOutcome::Mismatch
        );
        assert_eq!(second.get("key").await.unwrap(), Some(b"same".to_vec()));
        assert!(service.wait_for_retired_value_backends().await.is_err());
    }

    #[tokio::test]
    async fn source_load_cannot_publish_after_value_backend_retirement() {
        let service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
        let backend = service
            .backend("retired-load", Duration::from_secs(30), 8)
            .await;
        let clone = service.clone();
        let result = service
            .load_or_fill(backend, "key", None, || async move {
                clone.retire_value_backends();
                Ok(b"old".to_vec())
            })
            .await;
        assert!(result.is_err());
        assert_eq!(service.in_flight_loads().await, 0);
    }

    #[tokio::test]
    async fn construction_reservations_survive_cleanup_and_reject_overflow() {
        let service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
        let key = |index| SharedBackendKey {
            prefix: format!("reservation-{index}"),
            ttl: Duration::from_secs(30),
            max_capacity: 8,
            weighted: false,
            metrics_enabled: true,
            #[cfg(feature = "redis-cache")]
            redis_circuit_breaker: CircuitBreakerConfig::default(),
        };
        let mut leases = Vec::new();
        for index in 0..DEFAULT_MAX_SHARED_CACHE_BACKENDS {
            leases.push(service.construction_gate(&key(index)).unwrap());
        }
        service.clear_shared_backends();
        let same = service.construction_gate(&key(0)).unwrap();
        assert!(Arc::ptr_eq(&same.gate, &leases[0].gate));

        let rejected = service
            .shared_backend_slot(key(DEFAULT_MAX_SHARED_CACHE_BACKENDS), || async {
                panic!("rejected construction must not invoke its factory")
            })
            .await;
        assert!(rejected.health().await.is_err());
        assert!(rejected.get("key").await.is_err());
        assert!(rejected.set("key".into(), vec![]).await.is_err());
        assert!(rejected.invalidate("key").await.is_err());
        assert!(rejected.reconcile_local_state().await.is_err());
        assert_eq!(service.shared_backend_construction_count(), 0);

        drop(leases.pop());
        assert!(
            service
                .construction_gate(&key(DEFAULT_MAX_SHARED_CACHE_BACKENDS))
                .is_some()
        );
    }

    #[cfg(feature = "redis-cache")]
    #[tokio::test]
    async fn unreachable_configured_redis_surfaces_a_publish_error_instead_of_a_silent_false() {
        let service = CacheService::from_url(Some("redis://127.0.0.1:1/"));
        let mut subscriber = service.invalidations().subscribe_local();

        let error = service
            .publish_invalidation(CacheInvalidationMessage::new("cache.test", "key-1"))
            .await
            .unwrap_err();

        assert!(matches!(
            error,
            CacheInvalidationError::SharedTransport {
                local_subscribers: 1,
                ..
            }
        ));
        // Local delivery still happened before the shared transport failed.
        assert_eq!(subscriber.recv().await.unwrap().key, "key-1");
        assert_eq!(
            service.invalidations().stats().redis_publish_failure_total,
            1
        );
    }

    #[tokio::test]
    async fn invalidation_message_validation_rejects_empty_and_oversized_parts() {
        assert_eq!(
            CacheInvalidationMessage::try_new("", "key").unwrap_err(),
            CacheInvalidationMessageError::EmptyChannel
        );
        assert_eq!(
            CacheInvalidationMessage::try_new("cache.test", "   ").unwrap_err(),
            CacheInvalidationMessageError::EmptyKey
        );
        assert_eq!(
            CacheInvalidationMessage::try_new(
                "x".repeat(MAX_CACHE_INVALIDATION_CHANNEL_BYTES + 1),
                "key"
            )
            .unwrap_err(),
            CacheInvalidationMessageError::ChannelTooLong {
                length: MAX_CACHE_INVALIDATION_CHANNEL_BYTES + 1,
                maximum: MAX_CACHE_INVALIDATION_CHANNEL_BYTES,
            }
        );
        assert_eq!(
            CacheInvalidationMessage::try_new(
                "cache.test",
                "x".repeat(MAX_CACHE_INVALIDATION_KEY_BYTES + 1)
            )
            .unwrap_err(),
            CacheInvalidationMessageError::KeyTooLong {
                length: MAX_CACHE_INVALIDATION_KEY_BYTES + 1,
                maximum: MAX_CACHE_INVALIDATION_KEY_BYTES,
            }
        );

        let valid = CacheInvalidationMessage::try_new("cache.test", "key").unwrap();
        assert_eq!(valid.channel, "cache.test");
        assert_eq!(valid.key, "key");
    }

    #[tokio::test]
    async fn invalid_invalidation_message_is_not_published_locally() {
        let service = CacheService::from_url(None);
        let mut subscriber = service.invalidations().subscribe_local();

        let error = service
            .publish_invalidation(CacheInvalidationMessage::new("cache.test", ""))
            .await
            .unwrap_err();

        assert_eq!(
            error,
            CacheInvalidationError::InvalidMessage(CacheInvalidationMessageError::EmptyKey)
        );
        assert!(subscriber.try_recv().is_err());
    }

    #[tokio::test]
    async fn invalidation_stats_track_local_publish_and_rejections() {
        let service = CacheService::from_url(None);

        service
            .publish_invalidation(CacheInvalidationMessage::new("cache.test", "key-1"))
            .await
            .unwrap();
        service
            .publish_invalidation(CacheInvalidationMessage::new("cache.test", ""))
            .await
            .unwrap_err();

        let stats = service.invalidations().stats();
        assert_eq!(stats.local_published_total, 1);
        assert_eq!(stats.redis_publish_success_total, 0);
        assert_eq!(stats.redis_publish_failure_total, 0);
        assert_eq!(stats.rejected_total, 1);
    }

    #[tokio::test]
    async fn prometheus_metrics_include_invalidation_counters() {
        let service = CacheService::from_url(None);

        service
            .publish_invalidation(CacheInvalidationMessage::new("cache.test", "key-1"))
            .await
            .unwrap();
        service
            .publish_invalidation(CacheInvalidationMessage::new("", "key-2"))
            .await
            .unwrap_err();

        let metrics = service.prometheus_metrics().await;
        assert!(metrics.contains("rustok_cache_invalidation_local_published_total 1"));
        assert!(metrics.contains("rustok_cache_invalidation_rejected_total 1"));
        assert!(metrics.contains("rustok_cache_invalidation_redis_publish_success_total 0"));
        assert!(metrics.contains("rustok_cache_invalidation_redis_publish_failure_total 0"));
    }

    #[tokio::test]
    async fn local_channel_subscription_filters_other_namespaces() {
        let service = CacheService::from_url(None);
        let mut tenant_subscriber = service
            .invalidations()
            .subscribe_local_channel("tenant.cache.invalidate");
        let mut rbac_subscriber = service
            .invalidations()
            .subscribe_local_channel("rbac.cache.invalidate");

        service
            .publish_invalidation(CacheInvalidationMessage::new(
                "rbac.cache.invalidate",
                "role:admin",
            ))
            .await
            .unwrap();
        service
            .publish_invalidation(CacheInvalidationMessage::new(
                "tenant.cache.invalidate",
                "tenant-a",
            ))
            .await
            .unwrap();

        let tenant_message = tenant_subscriber.recv().await.unwrap();
        let rbac_message = rbac_subscriber.recv().await.unwrap();

        assert_eq!(tenant_subscriber.channel(), "tenant.cache.invalidate");
        assert_eq!(tenant_message.key, "tenant-a");
        assert_eq!(rbac_message.key, "role:admin");
    }

    #[test]
    fn invalidation_plan_distinguishes_local_required_and_constructed_transport() {
        let memory = CacheService::from_mode(CacheDeploymentMode::Memory, Some("redis://ignored/"));
        let memory_plan = memory.invalidations().subscription_plan();
        assert_eq!(memory_plan, CacheInvalidationSubscriptionPlan::LocalOnly);
        assert!(!memory_plan.requires_shared_delivery());
        assert!(!memory_plan.can_start_shared_worker());

        let invalid =
            CacheService::from_mode(CacheDeploymentMode::Redis, Some("://invalid-target"));
        let invalid_plan = invalid.invalidations().subscription_plan();
        assert_eq!(
            invalid_plan,
            CacheInvalidationSubscriptionPlan::SharedUnavailable
        );
        assert!(invalid_plan.requires_shared_delivery());
        assert!(!invalid_plan.can_start_shared_worker());

        let configured =
            CacheService::from_mode(CacheDeploymentMode::Redis, Some("redis://127.0.0.1:6379/0"));
        let configured_plan = configured.invalidations().subscription_plan();
        assert!(configured_plan.requires_shared_delivery());
        assert_eq!(
            configured_plan.can_start_shared_worker(),
            cfg!(feature = "redis-cache")
        );
    }

    #[tokio::test]
    async fn local_publication_counts_only_matching_and_wildcard_receivers() {
        let service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
        let invalidations = service.invalidations();
        let unrelated = invalidations.subscribe_local_channel("unrelated");
        let message = CacheInvalidationMessage::new("target", "key");
        let missing = invalidations.publish(message.clone()).await.unwrap();
        assert!(missing.local_delivery_missing());
        assert_eq!(missing.local_subscribers, 0);

        let mut wildcard = invalidations.subscribe_local();
        let mut target = invalidations.subscribe_local_channel("target");
        let published = invalidations.publish(message.clone()).await.unwrap();
        assert_eq!(published.local_subscribers, 2);
        assert!(!published.local_delivery_missing());
        assert_eq!(wildcard.recv().await.unwrap().key, "key");
        assert_eq!(target.recv().await.unwrap().key, "key");

        drop(target);
        drop(wildcard);
        drop(unrelated);
        assert!(invalidations.local_channels.lock().unwrap().is_empty());
        let missing = invalidations.publish(message).await.unwrap();
        assert!(missing.local_delivery_missing());
    }

    #[tokio::test]
    async fn unrelated_channel_burst_cannot_lag_a_typed_listener() {
        let service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
        let invalidations = service.invalidations();
        let mut target = invalidations.subscribe_local_channel("target");
        let mut noisy = invalidations.subscribe_local_channel("noisy");
        invalidations
            .publish(CacheInvalidationMessage::new("target", "initial"))
            .await
            .unwrap();
        for _ in 0..(LOCAL_INVALIDATION_CAPACITY + 1) {
            invalidations
                .publish(CacheInvalidationMessage::new("noisy", "burst"))
                .await
                .unwrap();
        }
        assert_eq!(target.recv().await.unwrap().key, "initial");
        assert!(matches!(
            noisy.recv().await,
            Err(broadcast::error::RecvError::Lagged(_))
        ));
        drop(invalidations);
        drop(service);
        assert!(matches!(
            target.recv().await,
            Err(broadcast::error::RecvError::Closed)
        ));
    }

    #[cfg(feature = "redis-cache")]
    #[tokio::test]
    async fn service_redis_timeout_bounds_stalled_operations() {
        let error = redis_with_timeout(
            "test Redis operation",
            std::future::pending::<Result<(), std::io::Error>>(),
        )
        .await
        .unwrap_err();

        assert!(matches!(
            error,
            CacheBackendOperationError::Timeout {
                operation,
                ..
            } if operation == "test Redis operation"
        ));
    }

    #[cfg(feature = "redis-cache")]
    #[tokio::test]
    async fn redis_subscription_rejects_empty_channel_before_connecting() {
        let service = CacheService::from_url(None);

        let error = service
            .invalidations()
            .consume_subscription(" ", |_| async {})
            .await
            .unwrap_err();

        assert!(matches!(
            error,
            CacheInvalidationTransportError::InvalidChannel(_)
        ));
        assert_eq!(service.invalidations().stats().rejected_total, 1);
    }

    #[cfg(feature = "redis-cache")]
    #[tokio::test]
    #[ignore = "requires a live Redis instance; set RUSTOK_CACHE_REAL_REDIS_URL"]
    async fn real_redis_publish_and_subscription_share_validated_channel_contract() {
        let Ok(redis_url) = std::env::var("RUSTOK_CACHE_REAL_REDIS_URL") else {
            #[allow(clippy::print_stderr)]
            {
                eprintln!(
                    "skipping real Redis cache invalidation test: RUSTOK_CACHE_REAL_REDIS_URL is not set"
                );
            }
            return;
        };
        let service = CacheService::from_url(Some(&redis_url));
        let channel = format!(
            "cache.integration.{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let key = "tenant:real-redis";
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let (message_tx, mut message_rx) = tokio::sync::mpsc::unbounded_channel();
        let listener = service.invalidations();
        let listener_channel = channel.clone();

        let listener_task = tokio::spawn(async move {
            listener
                .consume_subscription_with_ready(
                    &listener_channel,
                    move || async move {
                        ready_tx.send(()).expect("ready receiver dropped");
                    },
                    move |message| {
                        let message_tx = message_tx.clone();
                        async move {
                            drop(message_tx.send(message));
                        }
                    },
                )
                .await
        });

        tokio::time::timeout(Duration::from_secs(5), ready_rx)
            .await
            .expect("Redis subscription did not become ready")
            .expect("Redis subscription ready signal dropped");

        let outcome = service
            .publish_invalidation(CacheInvalidationMessage::try_new(&channel, key).unwrap())
            .await
            .expect("Redis invalidation publish must succeed against a live instance");
        assert!(outcome.redis_published);

        let message = tokio::time::timeout(Duration::from_secs(5), message_rx.recv())
            .await
            .expect("Redis invalidation message was not received")
            .expect("Redis invalidation receiver closed");
        assert_eq!(message.channel, channel);
        assert_eq!(message.key, key);

        listener_task.abort();
    }

    #[tokio::test]
    async fn backend_options_can_disable_instrumentation() {
        let service = CacheService::from_url(None);
        let backend = service
            .backend_with_options(
                "test-uninstrumented",
                Duration::from_secs(60),
                16,
                CacheBackendOptions {
                    metrics_enabled: false,
                    #[cfg(feature = "redis-cache")]
                    redis_circuit_breaker: CircuitBreakerConfig::default(),
                },
            )
            .await;

        backend
            .set("present".to_string(), b"value".to_vec())
            .await
            .unwrap();
        assert_eq!(
            backend.get("present").await.unwrap(),
            Some(b"value".to_vec())
        );

        let stats = backend.stats();
        assert_eq!(stats.hits, 0);
        assert_eq!(stats.misses, 0);
        assert_eq!(stats.entries, 1);
    }
}
