use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::FutureExt;
use rustok_cache::{
    CacheInvalidationMessage, CacheService, DurableCacheInvalidationRecord,
    LocalCacheInvalidationSubscription, VersionedCacheInvalidation,
};
use sea_orm::DatabaseConnection;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use uuid::Uuid;

use crate::error::{Error, Result};
use crate::middleware::channel::{ChannelCacheInvalidator, channel_cache_invalidator};
use crate::services::server_runtime_context::ServerRuntimeContext;
use crate::services::stop_handle::{StopHandle, await_worker_startup_or_stop};

pub const CHANNEL_RESOLUTION_INVALIDATION_CHANNEL: &str = "channel.resolution.generation.v1";
const CHANNEL_RESOLUTION_INVALIDATION_CAUSE: &str = "channel.resolution.changed";
const CHANNEL_RESOLUTION_INVALIDATION_KEY: &str = "*";
const CHANNEL_RESOLUTION_RECONCILE_INTERVAL: Duration = Duration::from_secs(5);
const CHANNEL_RESOLUTION_GENERATION_READ_TIMEOUT: Duration = Duration::from_secs(2);
const CHANNEL_RESOLUTION_VERIFICATION_MAX_AGE: Duration = CHANNEL_RESOLUTION_RECONCILE_INTERVAL
    .saturating_add(CHANNEL_RESOLUTION_GENERATION_READ_TIMEOUT);
const CHANNEL_RESOLUTION_WORKER_RESTART_DELAY: Duration = Duration::from_secs(1);

struct AbortOnDropInvalidationTask {
    task: Mutex<Option<JoinHandle<()>>>,
}

impl AbortOnDropInvalidationTask {
    fn new(task: JoinHandle<()>) -> Self {
        Self {
            task: Mutex::new(Some(task)),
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

impl Drop for AbortOnDropInvalidationTask {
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

#[derive(Default)]
struct ChannelCacheInvalidationHealth {
    state: RwLock<ChannelCacheVerification>,
}

#[derive(Default)]
struct ChannelCacheVerification {
    verified_at: Option<Instant>,
    failure_epoch: u64,
    pending_generation_floor: Option<u64>,
}

impl ChannelCacheInvalidationHealth {
    fn failure_epoch(&self) -> u64 {
        self.state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .failure_epoch
    }

    fn announce_generation(&self, generation: u64, applied: Option<u64>) {
        let mut state = self
            .state
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if applied.is_none_or(|applied| generation > applied)
            && state
                .pending_generation_floor
                .is_none_or(|floor| generation > floor)
        {
            state.pending_generation_floor = Some(generation);
            state.verified_at = None;
            state.failure_epoch = state.failure_epoch.saturating_add(1);
        }
    }

    fn pending_generation_floor(&self) -> Option<u64> {
        self.state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pending_generation_floor
    }

    fn mark_ready(&self, verified_at: Instant, observed_epoch: u64, generation: u64) {
        let mut state = self
            .state
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Only a read started after a worker failure or lag may restore the
        // cache. A concurrent check may be completing an older observation.
        // An announced floor survives *all* failed reads and supervisor
        // recovery until a new authoritative observation actually meets it.
        if state.failure_epoch == observed_epoch
            && observed_epoch != u64::MAX
            && state
                .pending_generation_floor
                .is_none_or(|floor| generation >= floor)
        {
            state.pending_generation_floor = None;
            state.verified_at = Some(verified_at);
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
            .is_some_and(|verified| {
                now.saturating_duration_since(verified) < CHANNEL_RESOLUTION_VERIFICATION_MAX_AGE
            })
    }
}

struct ChannelCacheInvalidationRuntime {
    local: AbortOnDropInvalidationTask,
    redis: Option<AbortOnDropInvalidationTask>,
    reconcile: AbortOnDropInvalidationTask,
    health: Arc<ChannelCacheInvalidationHealth>,
}

impl ChannelCacheInvalidationRuntime {
    fn is_running(&self) -> bool {
        self.local.is_running()
            && self.reconcile.is_running()
            && self
                .redis
                .as_ref()
                .is_none_or(AbortOnDropInvalidationTask::is_running)
    }

    fn is_ready(&self) -> bool {
        self.is_running() && self.health.is_ready()
    }

    fn abort(&self) {
        self.local.abort();
        if let Some(redis) = &self.redis {
            redis.abort();
        }
        self.reconcile.abort();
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
            .and_then(AbortOnDropInvalidationTask::take_task)
        {
            tasks.push(task);
        }
        if let Some(task) = self.reconcile.take_task() {
            tasks.push(task);
        }
        self.health.mark_failed();
        tasks
    }
}

#[derive(Clone)]
pub struct ChannelCacheInvalidationListenerHandle(Arc<ChannelCacheInvalidationRuntime>);

impl ChannelCacheInvalidationListenerHandle {
    #[cfg(test)]
    pub(crate) fn for_shutdown_test() -> (Self, Vec<tokio::task::AbortHandle>) {
        let local = tokio::spawn(std::future::pending());
        let reconcile = tokio::spawn(std::future::pending());
        let tasks = vec![local.abort_handle(), reconcile.abort_handle()];
        (
            Self::new(
                local,
                None,
                reconcile,
                Arc::new(ChannelCacheInvalidationHealth::default()),
            ),
            tasks,
        )
    }

    fn new(
        local: JoinHandle<()>,
        redis: Option<JoinHandle<()>>,
        reconcile: JoinHandle<()>,
        health: Arc<ChannelCacheInvalidationHealth>,
    ) -> Self {
        Self(Arc::new(ChannelCacheInvalidationRuntime {
            local: AbortOnDropInvalidationTask::new(local),
            redis: redis.map(AbortOnDropInvalidationTask::new),
            reconcile: AbortOnDropInvalidationTask::new(reconcile),
            health,
        }))
    }

    pub fn is_running(&self) -> bool {
        self.0.is_running()
    }

    pub fn is_ready(&self) -> bool {
        self.0.is_ready()
    }

    pub(crate) fn abort(&self) {
        self.0.abort();
    }

    pub(crate) fn take_tasks(&self) -> Vec<JoinHandle<()>> {
        self.0.take_tasks()
    }
}

#[derive(Clone, Default)]
struct ChannelCacheInvalidationListenerStartLock(
    Arc<tokio::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>>,
);

/// Registration survives cancelled startup and shutdown's handle extraction.
/// Only hosts that never attempted durable startup may use the local-only cache.
pub(crate) fn channel_invalidation_runtime_required(ctx: &ServerRuntimeContext) -> bool {
    ctx.shared_contains::<ChannelCacheInvalidationListenerStartLock>()
}

#[derive(Clone, Default)]
struct AppliedChannelResolutionGeneration(Arc<RwLock<Option<u64>>>);

impl AppliedChannelResolutionGeneration {
    fn current(&self) -> Option<u64> {
        *self
            .0
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn replace(&self, generation: u64) {
        *self
            .0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(generation);
    }
}

#[derive(Clone)]
struct ChannelCacheInvalidationListener {
    invalidator: ChannelCacheInvalidator,
    db: DatabaseConnection,
    applied: AppliedChannelResolutionGeneration,
    reconcile_lock: Arc<tokio::sync::Mutex<()>>,
    health: Arc<ChannelCacheInvalidationHealth>,
}

impl ChannelCacheInvalidationListener {
    fn new(ctx: &ServerRuntimeContext, health: Arc<ChannelCacheInvalidationHealth>) -> Self {
        Self {
            db: ctx.db_clone(),
            invalidator: channel_cache_invalidator(ctx),
            applied: AppliedChannelResolutionGeneration::default(),
            reconcile_lock: Arc::new(tokio::sync::Mutex::new(())),
            health,
        }
    }

    async fn read_generation(&self) -> Result<u64> {
        tokio::time::timeout(
            CHANNEL_RESOLUTION_GENERATION_READ_TIMEOUT,
            rustok_channel::read_resolution_invalidation_generation(&self.db),
        )
        .await
        .map_err(|_| Error::Cache("durable channel resolution generation read timed out".into()))?
        .map_err(|error| Error::Cache(error.to_string()))
    }

    async fn reconcile_generation(&self) -> Result<Option<u64>> {
        self.reconcile_generation_at_least(None).await
    }

    async fn reconcile_generation_at_least(&self, minimum: Option<u64>) -> Result<Option<u64>> {
        // Refuse cached decisions as soon as a newer notification arrives,
        // even if another worker is holding the reconciliation mutex. Its
        // earlier observation must not be able to restore readiness.
        self.reject_unobserved_generation(minimum);
        let _guard = self.reconcile_lock.lock().await;
        // Recheck after waiting: the applied baseline may have changed.
        self.reject_unobserved_generation(minimum);
        // The observation cannot be newer than the start of the database read.
        // A slow query or cache fence must not extend the validity of old data.
        let observed_epoch = self.health.failure_epoch();
        let observed_at = Instant::now();
        let result = self.reconcile_generation_inner(minimum).await;
        match result {
            Ok((changed, generation)) => {
                self.health
                    .mark_ready(observed_at, observed_epoch, generation);
                Ok(changed)
            }
            Err(error) => {
                self.health.mark_failed();
                Err(error)
            }
        }
    }

    fn reject_unobserved_generation(&self, minimum: Option<u64>) {
        if let Some(minimum) = minimum {
            self.health
                .announce_generation(minimum, self.applied.current());
        }
    }

    async fn reconcile_generation_inner(&self, minimum: Option<u64>) -> Result<(Option<u64>, u64)> {
        let generation = self.read_generation().await?;
        // Re-read the shared floor after DB IO: a later notification can arrive
        // while this worker is observing an older replica snapshot.
        let required = minimum
            .into_iter()
            .chain(self.health.pending_generation_floor())
            .max();
        if let Some(minimum) = required
            && generation < minimum
        {
            return Err(Error::Cache(format!(
                "durable channel resolution generation {generation} trails received {minimum}"
            )));
        }
        let previous = self.applied.current();
        let changed = previous != Some(generation);
        if changed || !self.health.is_ready() {
            // Recover from uncertainty without re-admitting entries held
            // before the failure, even when the owner generation is unchanged.
            self.invalidator.invalidate_all().await;
            self.applied.replace(generation);
        }
        if let Some(previous) = previous
            && generation < previous
        {
            tracing::error!(
                previous,
                current = generation,
                "Durable channel resolution generation regressed; cache baseline was rebuilt"
            );
            rustok_telemetry::metrics::record_event_error(
                CHANNEL_RESOLUTION_INVALIDATION_CHANNEL,
                "generation_regressed",
            );
        }
        Ok((changed.then_some(generation), generation))
    }

    async fn handle_message(&self, message: CacheInvalidationMessage) -> Result<()> {
        match Self::notified_generation(&message) {
            Ok(generation) => self
                .reconcile_generation_at_least(Some(generation))
                .await
                .map(|_| ()),
            Err(error) => {
                self.health.mark_failed();
                Err(error)
            }
        }
    }

    fn notified_generation(message: &CacheInvalidationMessage) -> Result<u64> {
        let event = VersionedCacheInvalidation::from_message(message)
            .map_err(|error| Error::Cache(error.to_string()))?;
        if event.channel != CHANNEL_RESOLUTION_INVALIDATION_CHANNEL {
            return Err(Error::Validation(format!(
                "unexpected channel cache invalidation channel {}",
                event.channel
            )));
        }
        if event.key != CHANNEL_RESOLUTION_INVALIDATION_KEY {
            return Err(Error::Validation(format!(
                "unexpected channel cache invalidation key {}",
                event.key
            )));
        }
        Ok(event.generation)
    }
}

#[tracing::instrument(skip(ctx), fields(%tenant_id))]
pub async fn publish_channel_resolution_invalidation(ctx: &ServerRuntimeContext, tenant_id: Uuid) {
    let generation = match tokio::time::timeout(
        CHANNEL_RESOLUTION_GENERATION_READ_TIMEOUT,
        rustok_channel::read_resolution_invalidation_generation(ctx.db()),
    )
    .await
    {
        Ok(Ok(generation)) => generation,
        Ok(Err(error)) => {
            tracing::error!(
                %tenant_id,
                %error,
                "Failed to read durable channel resolution generation after mutation"
            );
            rustok_telemetry::metrics::record_event_error(
                CHANNEL_RESOLUTION_INVALIDATION_CHANNEL,
                "generation_read_after_mutation",
            );
            return;
        }
        Err(_) => {
            tracing::warn!(
                %tenant_id,
                "Durable channel resolution generation read timed out after mutation; periodic reconciliation will recover"
            );
            rustok_telemetry::metrics::record_event_error(
                CHANNEL_RESOLUTION_INVALIDATION_CHANNEL,
                "generation_read_after_mutation_timeout",
            );
            return;
        }
    };

    let Some(cache) = ctx.shared_get::<CacheService>() else {
        tracing::warn!(
            %tenant_id,
            generation,
            "Channel cache invalidation fan-out is not initialized; periodic database reconciliation will recover"
        );
        return;
    };

    let emitted_at_unix_ms = match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(elapsed) => elapsed.as_millis().min(u128::from(u64::MAX)) as u64,
        Err(error) => {
            tracing::error!(%error, "Channel cache invalidation timestamp precedes Unix epoch");
            return;
        }
    };
    let record = match DurableCacheInvalidationRecord::new(
        Uuid::new_v4(),
        Some(tenant_id),
        CHANNEL_RESOLUTION_INVALIDATION_CHANNEL,
        CHANNEL_RESOLUTION_INVALIDATION_KEY,
        generation,
        emitted_at_unix_ms,
        CHANNEL_RESOLUTION_INVALIDATION_CAUSE,
        None,
    ) {
        Ok(record) => record,
        Err(error) => {
            tracing::error!(
                %tenant_id,
                generation,
                %error,
                "Invalid channel cache invalidation record"
            );
            return;
        }
    };

    match cache.invalidations().publish_durable(&record).await {
        Ok(outcome) => {
            if outcome.local_delivery_missing() {
                tracing::warn!(
                    %tenant_id,
                    generation,
                    "Channel cache invalidation has no local subscriber; durable reconciliation will recover"
                );
            }
        }
        Err(error) => {
            tracing::warn!(
                %tenant_id,
                generation,
                %error,
                "Channel cache invalidation fan-out failed; durable reconciliation will recover"
            );
            rustok_telemetry::metrics::record_event_error(
                CHANNEL_RESOLUTION_INVALIDATION_CHANNEL,
                "fanout_deferred",
            );
        }
    }
}

async fn run_local_worker(
    mut local: LocalCacheInvalidationSubscription,
    listener: ChannelCacheInvalidationListener,
) {
    loop {
        match local.recv().await {
            Ok(message) => {
                if let Err(error) = listener.handle_message(message).await {
                    tracing::error!(%error, "Local channel cache invalidation apply failed");
                    rustok_telemetry::metrics::record_event_error(
                        CHANNEL_RESOLUTION_INVALIDATION_CHANNEL,
                        "local_apply",
                    );
                }
            }
            Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                listener.health.mark_failed();
                tracing::warn!(skipped, "Channel cache invalidation listener lagged");
                if let Err(error) = listener.reconcile_generation().await {
                    tracing::error!(%error, "Channel cache recovery after local lag failed");
                }
            }
            Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                tracing::error!("Local channel cache invalidation subscription closed");
                return;
            }
        }
    }
}

async fn run_redis_worker(cache: CacheService, listener: ChannelCacheInvalidationListener) {
    let ready_listener = listener.clone();
    let handler_listener = listener.clone();
    let result = cache
        .invalidations()
        .consume_subscription_with_recovery(
            CHANNEL_RESOLUTION_INVALIDATION_CHANNEL,
            move || {
                let ready_listener = ready_listener.clone();
                async move {
                    if let Err(error) = ready_listener.reconcile_generation().await {
                        tracing::error!(
                            %error,
                            "Channel cache recovery after Redis subscribe failed"
                        );
                        return Err("channel cache post-subscribe recovery failed".into());
                    }
                    Ok(())
                }
            },
            move |message| {
                let handler_listener = handler_listener.clone();
                async move {
                    if let Err(error) = handler_listener.handle_message(message).await {
                        tracing::error!(
                            %error,
                            "Redis channel cache invalidation apply failed"
                        );
                    }
                }
            },
        )
        .await;
    tracing::warn!(
        ?result,
        "Channel cache Redis invalidation subscription stopped"
    );
}

async fn run_reconcile_worker(listener: ChannelCacheInvalidationListener) {
    let start = Instant::now() + CHANNEL_RESOLUTION_RECONCILE_INTERVAL;
    let mut interval = tokio::time::interval_at(start, CHANNEL_RESOLUTION_RECONCILE_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        match listener.reconcile_generation().await {
            Ok(Some(generation)) => {
                tracing::warn!(generation, "Reconciled missed channel cache invalidation");
            }
            Ok(None) => {}
            Err(error) if is_missing_generation_state(&error) => {
                tracing::debug!(
                    "Durable channel resolution generation is not installed yet; reconciliation will retry"
                );
            }
            Err(error) => {
                tracing::error!(
                    %error,
                    "Periodic channel cache invalidation reconciliation failed"
                );
                rustok_telemetry::metrics::record_event_error(
                    CHANNEL_RESOLUTION_INVALIDATION_CHANNEL,
                    "periodic_reconciliation",
                );
            }
        }
    }
}

async fn supervise_worker<F, Fut>(
    worker: &'static str,
    restart_reason: &'static str,
    health: Arc<ChannelCacheInvalidationHealth>,
    mut worker_factory: F,
) where
    F: FnMut() -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    loop {
        // Include synchronous setup in supervision. A live supervisor handle
        // alone does not mean its worker is alive or the cache is safe.
        let outcome = AssertUnwindSafe(async { worker_factory().await })
            .catch_unwind()
            .await;
        health.mark_failed();
        if outcome.is_err() {
            tracing::error!(
                worker,
                "Channel cache invalidation worker panicked; restarting"
            );
        } else {
            tracing::error!(
                worker,
                "Channel cache invalidation worker exited; restarting"
            );
        }
        rustok_telemetry::metrics::record_event_error(
            CHANNEL_RESOLUTION_INVALIDATION_CHANNEL,
            restart_reason,
        );
        tokio::time::sleep(CHANNEL_RESOLUTION_WORKER_RESTART_DELAY).await;
    }
}

fn spawn_supervised_worker<F, Fut>(
    worker: &'static str,
    restart_reason: &'static str,
    health: Arc<ChannelCacheInvalidationHealth>,
    worker_factory: F,
) -> JoinHandle<()>
where
    F: FnMut() -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    tokio::spawn(supervise_worker(
        worker,
        restart_reason,
        health,
        worker_factory,
    ))
}

pub async fn start_channel_cache_invalidation_listener(
    ctx: &ServerRuntimeContext,
    cache: CacheService,
) -> Result<()> {
    cache
        .invalidations()
        .declare_candidate_channel(CHANNEL_RESOLUTION_INVALIDATION_CHANNEL)?;
    ctx.shared_insert_if_absent(ChannelCacheInvalidationListenerStartLock::default());
    let start_lock = ctx
        .shared_get::<ChannelCacheInvalidationListenerStartLock>()
        .ok_or_else(|| {
            Error::Cache("channel invalidation start lock is unavailable".to_string())
        })?;
    let stop = StopHandle::ensure(ctx);
    let Some(mut start_guard) = await_worker_startup_or_stop(&stop, start_lock.0.lock()).await
    else {
        return Ok(());
    };

    let health = if let Some(existing) = ctx.shared_get::<ChannelCacheInvalidationListenerHandle>()
    {
        if existing.is_running() {
            return Ok(());
        }
        tracing::warn!("Channel cache invalidation runtime stopped; replacing workers");
        // A replacement listener must inherit any unobserved announced floor.
        // Restarting tasks is not evidence that the database caught up.
        let health = existing.0.health.clone();
        existing.abort();
        let tasks = existing.take_tasks();
        for task in &tasks {
            task.abort();
        }
        start_guard.extend(tasks);
        health
    } else {
        Arc::new(ChannelCacheInvalidationHealth::default())
    };
    if !crate::services::stop_handle::join_retiring_listener_tasks(
        &stop,
        &mut start_guard,
        "Channel cache invalidation",
    )
    .await
    {
        return Ok(());
    }

    let listener = ChannelCacheInvalidationListener::new(ctx, health.clone());
    let initial_local = cache
        .invalidations()
        .subscribe_local_channel(CHANNEL_RESOLUTION_INVALIDATION_CHANNEL);
    let Some(recovery) = await_worker_startup_or_stop(&stop, listener.reconcile_generation()).await
    else {
        return Ok(());
    };
    if let Err(error) = recovery
        && !is_missing_generation_state(&error)
    {
        tracing::warn!(%error, "Initial channel cache generation recovery deferred");
    }

    let first_local = Arc::new(Mutex::new(Some(initial_local)));
    let local_cache = cache.clone();
    let local_listener = listener.clone();
    let local_task =
        spawn_supervised_worker("local", "local_worker_restart", health.clone(), move || {
            let receiver = first_local
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
                .unwrap_or_else(|| {
                    local_cache
                        .invalidations()
                        .subscribe_local_channel(CHANNEL_RESOLUTION_INVALIDATION_CHANNEL)
                });
            run_local_worker(receiver, local_listener.clone())
        });

    let redis_task = if cache
        .invalidations()
        .subscription_plan()
        .can_start_shared_worker()
    {
        let redis_cache = cache.clone();
        let redis_listener = listener.clone();
        Some(spawn_supervised_worker(
            "redis",
            "redis_worker_restart",
            health.clone(),
            move || run_redis_worker(redis_cache.clone(), redis_listener.clone()),
        ))
    } else {
        None
    };

    let reconcile_listener = listener;
    let reconcile_task = spawn_supervised_worker(
        "reconcile",
        "reconcile_worker_restart",
        health.clone(),
        move || run_reconcile_worker(reconcile_listener.clone()),
    );

    ctx.shared_insert(ChannelCacheInvalidationListenerHandle::new(
        local_task,
        redis_task,
        reconcile_task,
        health,
    ));
    Ok(())
}

pub(crate) async fn take_listener_tasks_for_shutdown(
    ctx: &ServerRuntimeContext,
) -> Vec<JoinHandle<()>> {
    let start_lock =
        ctx.shared_get_or_insert_with(ChannelCacheInvalidationListenerStartLock::default);
    let mut start_guard = match tokio::time::timeout(Duration::from_secs(5), start_lock.0.lock())
        .await
    {
        Ok(guard) => guard,
        Err(_) => {
            tracing::warn!("Timed out waiting for channel invalidation startup during shutdown");
            crate::services::app_lifecycle::record_runtime_shutdown_failure(
                ctx,
                "channel cache startup barrier",
            );
            return Vec::new();
        }
    };
    let mut tasks = std::mem::take(&mut *start_guard);
    if let Some(listener) = ctx.shared_take::<ChannelCacheInvalidationListenerHandle>() {
        tasks.extend(listener.take_tasks());
    }
    tasks
}

fn is_missing_generation_state(error: &Error) -> bool {
    let message = error.to_string().to_ascii_lowercase();
    message.contains("channel_resolution_invalidation_state")
        && (message.contains("no such table")
            || message.contains("undefinedtable")
            || message.contains("does not exist"))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use sea_orm::{ConnectOptions, ConnectionTrait, Database, TransactionTrait};
    use tokio::time::{Duration, Instant};

    use super::{
        AppliedChannelResolutionGeneration, CHANNEL_RESOLUTION_VERIFICATION_MAX_AGE,
        ChannelCacheInvalidationHealth, ChannelCacheInvalidationListener,
        is_missing_generation_state, spawn_supervised_worker,
    };
    use crate::common::settings::RustokSettings;
    use crate::error::Error;
    use crate::services::server_runtime_context::ServerRuntimeContext;

    #[test]
    fn applied_generation_can_rebaseline_after_database_restore() {
        let state = AppliedChannelResolutionGeneration::default();
        state.replace(9);
        state.replace(3);
        assert_eq!(state.current(), Some(3));
    }

    #[test]
    fn readiness_requires_successful_reconciliation() {
        let health = Arc::new(ChannelCacheInvalidationHealth::default());
        assert!(!health.is_ready());
        health.mark_ready(Instant::now(), health.failure_epoch(), 1);
        assert!(health.is_ready());
        health.mark_failed();
        assert!(!health.is_ready());
    }

    #[test]
    fn readiness_expires_without_a_new_durable_observation() {
        let health = ChannelCacheInvalidationHealth::default();
        let checked_at = Instant::now();
        health.mark_ready(checked_at, health.failure_epoch(), 1);
        let deadline = checked_at + CHANNEL_RESOLUTION_VERIFICATION_MAX_AGE;
        assert!(health.is_ready_at(deadline - Duration::from_millis(1)));
        assert!(!health.is_ready_at(deadline));
        health.mark_ready(deadline, health.failure_epoch(), 1);
        assert!(health.is_ready_at(deadline));
    }

    #[test]
    fn in_flight_observation_cannot_undo_a_later_worker_failure() {
        let health = ChannelCacheInvalidationHealth::default();
        let before_failure = health.failure_epoch();
        health.mark_failed();
        health.mark_ready(Instant::now(), before_failure, 1);
        assert!(!health.is_ready());
        health.mark_ready(Instant::now(), health.failure_epoch(), 1);
        assert!(health.is_ready());
    }

    #[tokio::test]
    async fn newer_notification_disables_cache_before_waiting_for_reconciliation() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE channel_resolution_invalidation_state (scope TEXT PRIMARY KEY, generation BIGINT NOT NULL)",
        ).await.unwrap();
        db.execute_unprepared(
            "INSERT INTO channel_resolution_invalidation_state (scope, generation) VALUES ('resolution', 1)",
        ).await.unwrap();
        let ctx = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        let health = Arc::new(ChannelCacheInvalidationHealth::default());
        let listener = ChannelCacheInvalidationListener::new(&ctx, health.clone());
        listener.reconcile_generation().await.unwrap();
        assert!(health.is_ready());

        let held = listener.reconcile_lock.lock().await;
        let old_epoch = health.failure_epoch();
        let notification = listener.reconcile_generation_at_least(Some(2));
        tokio::pin!(notification);
        assert!(futures_util::poll!(&mut notification).is_pending());
        assert!(!health.is_ready());
        health.mark_ready(Instant::now(), old_epoch, 1);
        assert!(!health.is_ready());

        db.execute_unprepared("UPDATE channel_resolution_invalidation_state SET generation = 2")
            .await
            .unwrap();
        drop(held);
        assert_eq!(notification.await.unwrap(), Some(2));
        assert!(health.is_ready());
    }

    #[tokio::test]
    async fn failed_notification_floor_survives_periodic_recovery_and_lower_messages() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE channel_resolution_invalidation_state (scope TEXT PRIMARY KEY, generation BIGINT NOT NULL); INSERT INTO channel_resolution_invalidation_state VALUES ('resolution', 1)").await.unwrap();
        let ctx = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        let health = Arc::new(ChannelCacheInvalidationHealth::default());
        let listener = ChannelCacheInvalidationListener::new(&ctx, health.clone());
        listener.reconcile_generation().await.unwrap();
        assert!(health.is_ready());
        assert!(
            listener
                .reconcile_generation_at_least(Some(5))
                .await
                .is_err()
        );
        assert_eq!(health.pending_generation_floor(), Some(5));
        db.execute_unprepared("UPDATE channel_resolution_invalidation_state SET generation = 3")
            .await
            .unwrap();
        assert!(
            listener
                .reconcile_generation_at_least(Some(3))
                .await
                .is_err()
        );
        assert!(listener.reconcile_generation().await.is_err());
        assert!(!health.is_ready());
        assert_eq!(health.pending_generation_floor(), Some(5));
        db.execute_unprepared("UPDATE channel_resolution_invalidation_state SET generation = 5")
            .await
            .unwrap();
        assert_eq!(listener.reconcile_generation().await.unwrap(), Some(5));
        assert!(health.is_ready());
        assert_eq!(health.pending_generation_floor(), None);
    }

    #[tokio::test]
    async fn reconciliation_timeout_degrades_until_a_new_read_succeeds() {
        let mut options = ConnectOptions::new("sqlite::memory:");
        options
            .max_connections(1)
            .acquire_timeout(Duration::from_secs(10));
        let db = Database::connect(options).await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE channel_resolution_invalidation_state (scope TEXT PRIMARY KEY, generation BIGINT NOT NULL)",
        ).await.unwrap();
        db.execute_unprepared(
            "INSERT INTO channel_resolution_invalidation_state (scope, generation) VALUES ('resolution', 1)",
        ).await.unwrap();
        let ctx = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        let health = Arc::new(ChannelCacheInvalidationHealth::default());
        let listener = ChannelCacheInvalidationListener::new(&ctx, health.clone());
        assert_eq!(listener.reconcile_generation().await.unwrap(), Some(1));

        let hold_connection = db.begin().await.unwrap();
        let error = listener.reconcile_generation().await.unwrap_err();
        assert!(error.to_string().contains("generation read timed out"));
        assert!(!health.is_ready());

        hold_connection.commit().await.unwrap();
        assert_eq!(listener.reconcile_generation().await.unwrap(), None);
        assert!(health.is_ready());
    }

    #[tokio::test]
    async fn supervised_setup_panic_marks_the_cache_unready_before_restart() {
        let health = Arc::new(ChannelCacheInvalidationHealth::default());
        health.mark_ready(Instant::now(), health.failure_epoch(), 1);
        let worker = spawn_supervised_worker(
            "test",
            "test_worker_restart",
            health.clone(),
            || -> std::future::Ready<()> { panic!("simulated worker setup panic") },
        );
        tokio::time::timeout(Duration::from_secs(2), async {
            while health.is_ready() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("worker setup panic must mark the cache unready");
        assert!(
            !worker.is_finished(),
            "the supervisor must outlive the failed worker"
        );
        worker.abort();
        assert!(worker.await.unwrap_err().is_cancelled());
    }

    #[test]
    fn missing_generation_table_is_recognized() {
        assert!(is_missing_generation_state(&Error::Cache(
            "no such table: channel_resolution_invalidation_state".to_string()
        )));
        assert!(!is_missing_generation_state(&Error::Cache(
            "no such table: unrelated_table".to_string()
        )));
        assert!(!is_missing_generation_state(&Error::Cache(
            "connection refused".to_string()
        )));
    }
}
