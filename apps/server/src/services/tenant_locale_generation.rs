use std::panic::AssertUnwindSafe;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use futures_util::FutureExt;
use rustok_cache::{
    BoundedCacheInvalidationGapTracker, BoundedInvalidationTrackerError, CacheGenerationError,
    CacheInvalidationMessage, CacheInvalidationObservation, CacheInvalidationPayloadError,
    CacheService, LocalCacheInvalidationSubscription, VersionedCacheInvalidation,
    cache_backend_generation_snapshot,
};
use rustok_core::{Error, Result};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::middleware::locale::{
    invalidate_all_tenant_locale_cache, invalidate_tenant_locale_cache,
};
use crate::services::server_runtime_context::ServerRuntimeContext;
use crate::services::stop_handle::{StopHandle, await_worker_startup_or_stop, run_until_stopped};
use crate::services::tenant_cache_generation::{
    PLATFORM_POLICY_INVALIDATION_KEY, TENANT_CACHE_BACKEND_PREFIX, TENANT_CACHE_GENERATION_CHANNEL,
};

const TENANT_LOCALE_LISTENER_RESTART_DELAY: Duration = Duration::from_secs(1);
const TENANT_LOCALE_RECONCILE_INTERVAL: Duration = Duration::from_secs(30);
// The shared generation read has bounded connection and command I/O.
// Allow one reconciliation period plus a small I/O budget, not unlimited
// trust in the last successful read while a supervisor remains alive.
const TENANT_LOCALE_VERIFICATION_MAX_AGE: Duration =
    TENANT_LOCALE_RECONCILE_INTERVAL.saturating_add(Duration::from_secs(5));

#[derive(Default)]
struct TenantLocaleGenerationHealth {
    state: RwLock<TenantLocaleGenerationVerification>,
    verification_max_age: Option<Duration>,
}

#[derive(Default)]
struct TenantLocaleGenerationVerification {
    verified_at: Option<Instant>,
    failure_epoch: u64,
}

impl TenantLocaleGenerationHealth {
    fn new(redis_required: bool) -> Self {
        Self {
            verification_max_age: redis_required.then_some(TENANT_LOCALE_VERIFICATION_MAX_AGE),
            ..Self::default()
        }
    }

    fn failure_epoch(&self) -> u64 {
        self.state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .failure_epoch
    }

    fn mark_ready(&self, observed_at: Instant, observed_epoch: u64) {
        let mut state = self
            .state
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Supervisor failure notifications can arrive outside the async
        // operation gate. A previously started observation cannot undo one.
        if state.failure_epoch == observed_epoch && observed_epoch != u64::MAX {
            state.verified_at = Some(observed_at);
        }
    }

    fn mark_failed(&self) {
        let mut state = self
            .state
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.verified_at = None;
        state.failure_epoch = state.failure_epoch.saturating_add(1);
    }

    fn is_ready(&self) -> bool {
        self.is_ready_at(Instant::now())
    }

    fn is_ready_at(&self, now: Instant) -> bool {
        self.state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .verified_at
            .is_some_and(|verified_at| {
                self.verification_max_age
                    .is_none_or(|max_age| now.saturating_duration_since(verified_at) < max_age)
            })
    }
}

#[derive(Clone)]
struct TenantLocaleGenerationListener {
    ctx: ServerRuntimeContext,
    cache: CacheService,
    tracker: BoundedCacheInvalidationGapTracker,
    // Local, Redis and periodic reconciliation share a receipt/generation
    // tracker and a readiness flag. Serialize the whole observe -> invalidate
    // -> acknowledge -> health transition, not just the in-memory tracker CAS.
    // Clones must use the same lock across all three task owners.
    operation_gate: Arc<tokio::sync::Mutex<()>>,
    health: Arc<TenantLocaleGenerationHealth>,
}

impl TenantLocaleGenerationListener {
    fn new(
        ctx: ServerRuntimeContext,
        cache: CacheService,
        health: Arc<TenantLocaleGenerationHealth>,
    ) -> Self {
        Self {
            ctx,
            cache,
            tracker: BoundedCacheInvalidationGapTracker::default(),
            operation_gate: Arc::new(tokio::sync::Mutex::new(())),
            health,
        }
    }

    async fn current_generation(&self) -> Result<u64> {
        if self.cache.redis_configuration_present() {
            if !self.cache.redis_client_initialized() {
                return Err(Error::Cache(
                    "Redis is configured but the tenant locale generation client is unavailable"
                        .to_string(),
                ));
            }
            return match self
                .cache
                .namespace_generations()
                .read_verified_shared(TENANT_CACHE_BACKEND_PREFIX)
                .await
            {
                Ok(generation) => Ok(generation.value()),
                Err(CacheGenerationError::GenerationRegressed { local, shared }) => {
                    invalidate_all_tenant_locale_cache(&self.ctx).await;
                    tracing::error!(
                        local,
                        shared,
                        "Tenant locale shared generation regressed; cache cleared and readiness remains failed"
                    );
                    rustok_telemetry::metrics::record_event_error(
                        "tenant.locale.generation",
                        "generation_regressed",
                    );
                    Err(Error::Cache(format!(
                        "tenant locale shared generation regressed from {local} to {shared}"
                    )))
                }
                Err(error) => Err(Error::Cache(error.to_string())),
            };
        }

        let snapshot = cache_backend_generation_snapshot(TENANT_CACHE_BACKEND_PREFIX)
            .map_err(|error| Error::Cache(error.to_string()))?;
        Ok(if snapshot.trusted {
            snapshot.generation
        } else {
            0
        })
    }

    async fn recover_if_advanced(&self) -> Result<u64> {
        let _operation_guard = self.operation_gate.lock().await;
        let observed_epoch = self.health.failure_epoch();
        let observed_at = Instant::now();
        let result = self.recover_if_advanced_inner().await;
        match &result {
            Ok(_) => self.health.mark_ready(observed_at, observed_epoch),
            Err(_) => self.health.mark_failed(),
        }
        result
    }

    async fn recover_if_advanced_inner(&self) -> Result<u64> {
        let generation = self.current_generation().await?;
        let previous = self
            .tracker
            .last_generation(TENANT_CACHE_GENERATION_CHANNEL);

        match previous {
            None => invalidate_all_tenant_locale_cache(&self.ctx).await,
            Some(previous) if generation == previous => {
                // A failed listener invalidates trust in the old local
                // snapshot even when durable generation has not advanced.
                if !self.health.is_ready() {
                    invalidate_all_tenant_locale_cache(&self.ctx).await;
                }
            }
            Some(previous) if generation > previous => {
                invalidate_all_tenant_locale_cache(&self.ctx).await;
            }
            Some(previous) => {
                invalidate_all_tenant_locale_cache(&self.ctx).await;
                tracing::error!(
                    previous,
                    current = generation,
                    "Tenant locale generation regressed; cache cleared and readiness remains failed"
                );
                rustok_telemetry::metrics::record_event_error(
                    "tenant.locale.generation",
                    "generation_regressed",
                );
                return Err(Error::Cache(format!(
                    "tenant locale generation regressed from {previous} to {generation}"
                )));
            }
        }

        acknowledge_locale_recovery(&self.tracker, generation)?;
        Ok(generation)
    }

    async fn handle_message(&self, message: CacheInvalidationMessage) -> Result<()> {
        let _operation_guard = self.operation_gate.lock().await;
        let observed_epoch = self.health.failure_epoch();
        let observed_at = Instant::now();
        let result = async {
            let event = VersionedCacheInvalidation::from_message(&message)
                .map_err(|error| Error::Cache(error.to_string()))?;
            if event.channel != TENANT_CACHE_GENERATION_CHANNEL {
                return Err(Error::Validation(format!(
                    "unexpected tenant locale invalidation channel {}",
                    event.channel
                )));
            }

            let durable = self.current_generation().await?;
            if durable < event.generation {
                return Err(Error::Cache(format!(
                    "shared tenant locale generation {durable} trails received {}",
                    event.generation
                )));
            }
            // A duplicate or tenant-specific notification can be the first
            // successful observation after failure. Do not restore trust in
            // unrelated cached entries without rotating their local versions.
            if !self.health.is_ready() {
                invalidate_all_tenant_locale_cache(&self.ctx).await;
            }
            self.handle_event(event, durable).await
        }
        .await;
        match &result {
            Ok(()) => self.health.mark_ready(observed_at, observed_epoch),
            Err(_) => self.health.mark_failed(),
        }
        result
    }

    async fn handle_event(&self, event: VersionedCacheInvalidation, durable: u64) -> Result<()> {
        match self.tracker.observe(&event) {
            CacheInvalidationObservation::InOrder { generation } => {
                if durable > generation {
                    invalidate_all_tenant_locale_cache(&self.ctx).await;
                    acknowledge_locale_recovery(&self.tracker, durable)?;
                    return Ok(());
                }

                if event.key == "*" || event.key == PLATFORM_POLICY_INVALIDATION_KEY {
                    invalidate_all_tenant_locale_cache(&self.ctx).await;
                } else if let Ok(tenant_id) = Uuid::parse_str(&event.key)
                    && !tenant_id.is_nil()
                {
                    invalidate_tenant_locale_cache(&self.ctx, tenant_id).await;
                } else {
                    // A durable generation with unknown coordinates cannot
                    // prove which tenant changed. Clear before acknowledging,
                    // just as the tenant effective-policy listener does.
                    invalidate_all_tenant_locale_cache(&self.ctx).await;
                    tracing::warn!(
                        error_code = "tenant_locale_generation_invalid_key",
                        "Invalid tenant locale generation key; invalidated all locale policies"
                    );
                }
                acknowledge_locale_applied(&self.tracker, generation)?;
            }
            CacheInvalidationObservation::Duplicate { generation } => {
                if durable > generation {
                    invalidate_all_tenant_locale_cache(&self.ctx).await;
                    acknowledge_locale_recovery(&self.tracker, durable)?;
                }
            }
            CacheInvalidationObservation::Stale { last, .. } => {
                if durable < last {
                    return Err(Error::Cache(format!(
                        "shared tenant locale generation {durable} regressed below applied {last}"
                    )));
                }
                if durable > last {
                    invalidate_all_tenant_locale_cache(&self.ctx).await;
                    acknowledge_locale_recovery(&self.tracker, durable)?;
                }
            }
            CacheInvalidationObservation::UnverifiedFirst { .. }
            | CacheInvalidationObservation::Gap { .. } => {
                invalidate_all_tenant_locale_cache(&self.ctx).await;
                acknowledge_locale_recovery(&self.tracker, durable)?;
            }
        }
        Ok(())
    }
}

fn acknowledge_locale_applied(
    tracker: &BoundedCacheInvalidationGapTracker,
    generation: u64,
) -> Result<()> {
    match tracker.acknowledge_applied(TENANT_CACHE_GENERATION_CHANNEL, generation) {
        Ok(_) => Ok(()),
        Err(BoundedInvalidationTrackerError::Payload(
            CacheInvalidationPayloadError::OffsetRegressed { current, proposed },
        )) if current >= proposed => Ok(()),
        Err(error) => Err(Error::Cache(error.to_string())),
    }
}

fn acknowledge_locale_recovery(
    tracker: &BoundedCacheInvalidationGapTracker,
    generation: u64,
) -> Result<()> {
    match tracker.acknowledge_recovery(TENANT_CACHE_GENERATION_CHANNEL, generation) {
        Ok(_) => Ok(()),
        Err(BoundedInvalidationTrackerError::Payload(
            CacheInvalidationPayloadError::OffsetRegressed { current, proposed },
        )) if current >= proposed => Ok(()),
        Err(error) => Err(Error::Cache(error.to_string())),
    }
}

struct AbortOnDropTenantLocaleTask {
    task: std::sync::Mutex<Option<JoinHandle<()>>>,
}

impl AbortOnDropTenantLocaleTask {
    fn new(task: JoinHandle<()>) -> Self {
        Self {
            task: std::sync::Mutex::new(Some(task)),
        }
    }

    fn is_running(&self) -> bool {
        self.task
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .is_some_and(|task| !task.is_finished())
    }

    fn abort(&self) {
        if let Some(task) = self
            .task
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            task.abort();
        }
    }

    fn take_task(&self) -> Option<JoinHandle<()>> {
        self.task
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
}

impl Drop for AbortOnDropTenantLocaleTask {
    fn drop(&mut self) {
        if let Some(task) = self
            .task
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            task.abort();
        }
    }
}

struct TenantLocaleGenerationRuntime {
    local: AbortOnDropTenantLocaleTask,
    redis: Option<AbortOnDropTenantLocaleTask>,
    reconcile: Option<AbortOnDropTenantLocaleTask>,
    redis_required: bool,
    health: Arc<TenantLocaleGenerationHealth>,
}

impl TenantLocaleGenerationRuntime {
    fn is_running(&self) -> bool {
        self.local.is_running()
            && self.redis.as_ref().is_none_or(|task| task.is_running())
            && (!self.redis_required
                || self
                    .reconcile
                    .as_ref()
                    .is_some_and(|task| task.is_running()))
    }

    fn is_ready(&self) -> bool {
        self.is_running() && self.health.is_ready()
    }

    fn abort(&self) {
        self.local.abort();
        if let Some(redis) = &self.redis {
            redis.abort();
        }
        if let Some(reconcile) = &self.reconcile {
            reconcile.abort();
        }
        self.health.mark_failed();
    }

    fn take_tasks(&self) -> Vec<JoinHandle<()>> {
        let mut tasks = Vec::with_capacity(3);
        if let Some(task) = self.local.take_task() {
            tasks.push(task);
        }
        if let Some(task) = self
            .redis
            .as_ref()
            .and_then(AbortOnDropTenantLocaleTask::take_task)
        {
            tasks.push(task);
        }
        if let Some(task) = self
            .reconcile
            .as_ref()
            .and_then(AbortOnDropTenantLocaleTask::take_task)
        {
            tasks.push(task);
        }
        self.health.mark_failed();
        tasks
    }
}

#[derive(Clone)]
pub struct TenantLocaleGenerationListenerHandle(Arc<TenantLocaleGenerationRuntime>);

impl TenantLocaleGenerationListenerHandle {
    fn new(
        local: JoinHandle<()>,
        redis: Option<JoinHandle<()>>,
        reconcile: Option<JoinHandle<()>>,
        redis_required: bool,
        health: Arc<TenantLocaleGenerationHealth>,
    ) -> Self {
        Self(Arc::new(TenantLocaleGenerationRuntime {
            local: AbortOnDropTenantLocaleTask::new(local),
            redis: redis.map(AbortOnDropTenantLocaleTask::new),
            reconcile: reconcile.map(AbortOnDropTenantLocaleTask::new),
            redis_required,
            health,
        }))
    }

    pub fn is_running(&self) -> bool {
        self.0.is_running()
    }

    pub fn is_ready(&self) -> bool {
        self.0.is_ready()
    }

    pub(crate) fn take_tasks(&self) -> Vec<JoinHandle<()>> {
        self.0.take_tasks()
    }

    fn abort(&self) {
        self.0.abort();
    }
}

#[derive(Clone, Default)]
struct TenantLocaleGenerationStartLock(Arc<tokio::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>>);

pub async fn start_tenant_locale_generation_listener(
    ctx: &ServerRuntimeContext,
    cache: CacheService,
) {
    let candidate = TenantLocaleGenerationStartLock::default();
    ctx.shared_insert_if_absent(candidate.clone());
    let start_lock = ctx
        .shared_get::<TenantLocaleGenerationStartLock>()
        .unwrap_or(candidate);
    let stop = StopHandle::ensure(ctx);
    let Some(mut start_guard) = await_worker_startup_or_stop(&stop, start_lock.0.lock()).await
    else {
        return;
    };

    if let Some(existing) = ctx.shared_get::<TenantLocaleGenerationListenerHandle>() {
        if existing.is_running() {
            return;
        }
        tracing::warn!("Tenant locale generation runtime stopped; replacing workers");
        existing.abort();
        let tasks = existing.take_tasks();
        for task in &tasks {
            task.abort();
        }
        start_guard.extend(tasks);
    }
    if !crate::services::stop_handle::join_retiring_listener_tasks(
        &stop,
        &mut start_guard,
        "Tenant locale generation",
    )
    .await
    {
        return;
    }

    let redis_required = cache.redis_configuration_present();
    let health = Arc::new(TenantLocaleGenerationHealth::new(redis_required));
    let listener =
        TenantLocaleGenerationListener::new(ctx.clone(), cache.clone(), Arc::clone(&health));
    let initial_local = cache
        .invalidations()
        .subscribe_local_channel(TENANT_CACHE_GENERATION_CHANNEL);
    let Some(recovery) = await_worker_startup_or_stop(&stop, listener.recover_if_advanced()).await
    else {
        return;
    };
    let initial_recovery_succeeded = recovery.is_ok();
    if let Err(error) = recovery {
        tracing::warn!(%error, "Tenant locale generation startup recovery failed");
        rustok_telemetry::metrics::record_event_error(
            "tenant.locale.generation",
            "startup_recovery",
        );
    }

    let local_task = tokio::spawn(run_until_stopped(
        stop.subscribe(),
        supervise_local_listener(listener.clone(), initial_local, initial_recovery_succeeded),
    ));
    let redis_task = cache.redis_client_initialized().then(|| {
        tokio::spawn(run_until_stopped(
            stop.subscribe(),
            supervise_redis_listener(listener.clone()),
        ))
    });
    let reconcile_task = redis_required.then(|| {
        tokio::spawn(run_until_stopped(
            stop.subscribe(),
            run_periodic_reconciliation(listener),
        ))
    });

    ctx.shared_insert(TenantLocaleGenerationListenerHandle::new(
        local_task,
        redis_task,
        reconcile_task,
        redis_required,
        health,
    ));
}

pub(crate) async fn take_listener_tasks_for_shutdown(
    ctx: &ServerRuntimeContext,
) -> Vec<JoinHandle<()>> {
    let start_lock = ctx.shared_get_or_insert_with(TenantLocaleGenerationStartLock::default);
    let mut start_guard =
        match tokio::time::timeout(Duration::from_secs(5), start_lock.0.lock()).await {
            Ok(guard) => guard,
            Err(_) => {
                tracing::warn!(
                    "Timed out waiting for tenant locale generation startup during shutdown"
                );
                crate::services::app_lifecycle::record_runtime_shutdown_failure(
                    ctx,
                    "tenant locale startup barrier",
                );
                return Vec::new();
            }
        };
    let mut tasks = std::mem::take(&mut *start_guard);
    if let Some(listener) = ctx.shared_take::<TenantLocaleGenerationListenerHandle>() {
        tasks.extend(listener.take_tasks());
    }
    tasks
}

async fn recover_local_listener_until_ready(
    listener: &TenantLocaleGenerationListener,
    recovery_reason: &'static str,
) {
    loop {
        match listener.recover_if_advanced().await {
            Ok(_) => return,
            Err(error) => {
                tracing::warn!(
                    %error,
                    recovery_reason,
                    "Tenant locale generation local recovery failed; retrying"
                );
                rustok_telemetry::metrics::record_event_error(
                    "tenant.locale.generation",
                    recovery_reason,
                );
                tokio::time::sleep(TENANT_LOCALE_LISTENER_RESTART_DELAY).await;
            }
        }
    }
}

async fn supervise_local_listener(
    listener: TenantLocaleGenerationListener,
    initial: LocalCacheInvalidationSubscription,
    initial_recovery_succeeded: bool,
) {
    let mut initial = Some(initial);
    let mut initial_recovery_succeeded = initial_recovery_succeeded;
    loop {
        let subscription = initial.take().unwrap_or_else(|| {
            listener
                .cache
                .invalidations()
                .subscribe_local_channel(TENANT_CACHE_GENERATION_CHANNEL)
        });
        let needs_recovery = !initial_recovery_succeeded;
        initial_recovery_succeeded = false;
        let run_listener = listener.clone();
        let outcome = AssertUnwindSafe(async move {
            if needs_recovery {
                recover_local_listener_until_ready(&run_listener, "local_restart_recovery").await;
            }
            run_local_listener(run_listener, subscription).await;
        })
        .catch_unwind()
        .await;
        listener.health.mark_failed();
        if outcome.is_err() {
            tracing::error!("Tenant locale generation local listener panicked; restarting");
        } else {
            tracing::warn!("Tenant locale generation local listener exited; restarting");
        }
        rustok_telemetry::metrics::record_event_error("tenant.locale.generation", "local_restart");
        tokio::time::sleep(TENANT_LOCALE_LISTENER_RESTART_DELAY).await;
    }
}

async fn run_local_listener(
    listener: TenantLocaleGenerationListener,
    mut subscription: LocalCacheInvalidationSubscription,
) {
    loop {
        match subscription.recv().await {
            Ok(message) => {
                if let Err(error) = listener.handle_message(message).await {
                    tracing::error!(%error, "Tenant locale generation local apply failed");
                    rustok_telemetry::metrics::record_event_error(
                        "tenant.locale.generation",
                        "local_apply",
                    );
                    recover_local_listener_until_ready(&listener, "local_apply_recovery").await;
                }
            }
            Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                listener.health.mark_failed();
                tracing::warn!(skipped, "Tenant locale generation local listener lagged");
                recover_local_listener_until_ready(&listener, "local_lag_recovery").await;
            }
            Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                listener.health.mark_failed();
                return;
            }
        }
    }
}

async fn supervise_redis_listener(listener: TenantLocaleGenerationListener) {
    loop {
        let outcome = AssertUnwindSafe(run_redis_listener(listener.clone()))
            .catch_unwind()
            .await;
        listener.health.mark_failed();
        match outcome {
            Ok(Ok(())) => {
                tracing::warn!("Tenant locale generation Redis listener exited; reconnecting")
            }
            Ok(Err(error)) => {
                tracing::warn!(%error, "Tenant locale generation Redis listener failed; reconnecting")
            }
            Err(_) => {
                tracing::error!("Tenant locale generation Redis listener panicked; reconnecting")
            }
        }
        rustok_telemetry::metrics::record_event_error("tenant.locale.generation", "redis_restart");
        tokio::time::sleep(TENANT_LOCALE_LISTENER_RESTART_DELAY).await;
    }
}

async fn run_redis_listener(listener: TenantLocaleGenerationListener) -> Result<()> {
    let invalidations = listener.cache.invalidations();
    let ready_listener = listener.clone();
    let handler_listener = listener;
    invalidations
        .consume_subscription_with_recovery(
            TENANT_CACHE_GENERATION_CHANNEL,
            move || async move {
                if let Err(error) = ready_listener.recover_if_advanced().await {
                    tracing::error!(%error, "Tenant locale generation Redis ready recovery failed");
                    rustok_telemetry::metrics::record_event_error(
                        "tenant.locale.generation",
                        "redis_ready_recovery",
                    );
                    return Err("tenant locale post-subscribe recovery failed".into());
                }
                Ok(())
            },
            move |message| {
                let handler_listener = handler_listener.clone();
                async move {
                    if let Err(error) = handler_listener.handle_message(message).await {
                        tracing::error!(%error, "Tenant locale generation Redis apply failed");
                        rustok_telemetry::metrics::record_event_error(
                            "tenant.locale.generation",
                            "redis_apply",
                        );
                    }
                }
            },
        )
        .await
        .map_err(|error| Error::Cache(error.to_string()))
}

async fn run_periodic_reconciliation(listener: TenantLocaleGenerationListener) {
    run_periodic_reconciliation_with_interval(listener, TENANT_LOCALE_RECONCILE_INTERVAL).await;
}

async fn run_periodic_reconciliation_with_interval(
    listener: TenantLocaleGenerationListener,
    reconcile_interval: Duration,
) {
    let start = tokio::time::Instant::now() + reconcile_interval;
    let mut interval = tokio::time::interval_at(start, reconcile_interval);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        if let Err(error) = listener.recover_if_advanced().await {
            tracing::warn!(%error, "Tenant locale generation periodic reconciliation failed");
            rustok_telemetry::metrics::record_event_error(
                "tenant.locale.generation",
                "periodic_reconciliation",
            );
        }
    }
}

#[cfg(test)]
mod health_tests {
    use super::{TENANT_LOCALE_VERIFICATION_MAX_AGE, TenantLocaleGenerationHealth};
    use std::time::{Duration, Instant};

    #[test]
    fn redis_verification_expires_but_memory_only_does_not_require_remote_refresh() {
        let now = Instant::now();
        let redis = TenantLocaleGenerationHealth::new(true);
        let memory = TenantLocaleGenerationHealth::new(false);
        for health in [&redis, &memory] {
            assert!(!health.is_ready_at(now));
            health.mark_ready(now, health.failure_epoch());
            assert!(health.is_ready_at(now));
        }
        let deadline = now + TENANT_LOCALE_VERIFICATION_MAX_AGE;
        assert!(redis.is_ready_at(deadline - Duration::from_millis(1)));
        assert!(!redis.is_ready_at(deadline));
        assert!(memory.is_ready_at(deadline));
        // Completing an old, slow observation must not extend its lifetime.
        redis.mark_ready(now, redis.failure_epoch());
        assert!(!redis.is_ready_at(deadline));
        redis.mark_ready(deadline, redis.failure_epoch());
        assert!(redis.is_ready_at(deadline));
    }

    #[test]
    fn older_observation_cannot_restore_readiness_after_worker_failure() {
        let health = TenantLocaleGenerationHealth::default();
        health.mark_ready(Instant::now(), health.failure_epoch());
        assert!(health.is_ready());

        let before_failure = health.failure_epoch();
        health.mark_failed();
        health.mark_ready(Instant::now(), before_failure);
        assert!(!health.is_ready());

        health.mark_ready(Instant::now(), health.failure_epoch());
        assert!(health.is_ready());
    }
}

#[cfg(test)]
#[path = "tenant_locale_generation_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "tenant_locale_generation_durable_ahead_tests.rs"]
mod durable_ahead_tests;
