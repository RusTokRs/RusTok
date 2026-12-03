use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::FutureExt;
use rustok_cache::{
    BoundedCacheInvalidationGapTracker, BoundedInvalidationTrackerError, CacheInvalidationMessage,
    CacheInvalidationObservation, CacheInvalidationOutcome, CacheInvalidationPayloadError,
    CacheService, DurableCacheInvalidationRecord, LocalCacheInvalidationSubscription,
    VersionedCacheInvalidation,
};
use sea_orm::DatabaseConnection;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::error::{Error, Result};
use crate::services::rbac_invalidation_generation::{
    RbacInvalidationGenerationState, ensure_rbac_invalidation_generation_state,
    read_rbac_invalidation_generation_for_cache_recovery,
};
use crate::services::rbac_runtime::invalidate_all_user_permissions_cache;
use crate::services::server_runtime_context::ServerRuntimeContext;
use crate::services::stop_handle::{StopHandle, await_worker_startup_or_stop};

pub const RBAC_PERMISSION_INVALIDATION_CHANNEL: &str = "rbac.permissions.generation.v1";
const RBAC_PERMISSION_INVALIDATION_CAUSE: &str = "rbac.user.permissions.changed";
const RBAC_PERMISSION_INVALIDATE_ALL_KEY: &str = "*";
const RBAC_PERMISSION_RECONCILE_INTERVAL: Duration = Duration::from_secs(30);
const RBAC_PERMISSION_WORKER_RESTART_DELAY: Duration = Duration::from_secs(1);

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

struct RbacCacheInvalidationRuntime {
    local: AbortOnDropInvalidationTask,
    redis: Option<AbortOnDropInvalidationTask>,
    reconcile: AbortOnDropInvalidationTask,
}

impl RbacCacheInvalidationRuntime {
    fn is_running(&self) -> bool {
        self.local.is_running()
            && self.reconcile.is_running()
            && self.redis.as_ref().is_none_or(|redis| redis.is_running())
    }

    fn abort(&self) {
        self.local.abort();
        if let Some(redis) = &self.redis {
            redis.abort();
        }
        self.reconcile.abort();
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
        tasks
    }
}

#[derive(Clone)]
pub struct RbacCacheInvalidationListenerHandle(Arc<RbacCacheInvalidationRuntime>);

impl RbacCacheInvalidationListenerHandle {
    #[cfg(test)]
    pub(crate) fn for_shutdown_test() -> (Self, Vec<tokio::task::AbortHandle>) {
        let local = tokio::spawn(std::future::pending());
        let reconcile = tokio::spawn(std::future::pending());
        let tasks = vec![local.abort_handle(), reconcile.abort_handle()];
        (Self::new(local, None, reconcile), tasks)
    }

    fn new(
        local: JoinHandle<()>,
        redis: Option<JoinHandle<()>>,
        reconcile: JoinHandle<()>,
    ) -> Self {
        Self(Arc::new(RbacCacheInvalidationRuntime {
            local: AbortOnDropInvalidationTask::new(local),
            redis: redis.map(AbortOnDropInvalidationTask::new),
            reconcile: AbortOnDropInvalidationTask::new(reconcile),
        }))
    }

    pub fn is_running(&self) -> bool {
        self.0.is_running()
    }

    pub(crate) fn abort(&self) {
        self.0.abort();
    }

    pub(crate) fn take_tasks(&self) -> Vec<JoinHandle<()>> {
        self.0.take_tasks()
    }

    #[cfg(test)]
    fn abort_local(&self) {
        self.0.local.abort();
    }
}

#[derive(Clone, Default)]
struct RbacCacheInvalidationListenerStartLock(Arc<tokio::sync::Mutex<()>>);

#[derive(Debug, Clone, PartialEq, Eq)]
enum RbacInvalidationTarget {
    All,
    User { tenant_id: Uuid, user_id: Uuid },
}

fn acknowledge_rbac_applied_generation(
    tracker: &BoundedCacheInvalidationGapTracker,
    generation: u64,
) -> Result<()> {
    match tracker.acknowledge_applied(RBAC_PERMISSION_INVALIDATION_CHANNEL, generation) {
        Ok(_) => Ok(()),
        Err(BoundedInvalidationTrackerError::Payload(
            CacheInvalidationPayloadError::OffsetRegressed { current, proposed },
        )) if current >= proposed => Ok(()),
        Err(error) => Err(Error::Cache(error.to_string())),
    }
}

fn acknowledge_rbac_recovery(
    tracker: &BoundedCacheInvalidationGapTracker,
    generation: u64,
) -> Result<()> {
    match tracker.acknowledge_recovery(RBAC_PERMISSION_INVALIDATION_CHANNEL, generation) {
        Ok(_) => Ok(()),
        Err(BoundedInvalidationTrackerError::Payload(
            CacheInvalidationPayloadError::OffsetRegressed { current, proposed },
        )) if current >= proposed => Ok(()),
        Err(error) => Err(Error::Cache(error.to_string())),
    }
}

#[derive(Clone)]
struct RbacCacheInvalidationListener {
    db: DatabaseConnection,
    durable_state: RbacInvalidationGenerationState,
    tracker: BoundedCacheInvalidationGapTracker,
}

impl RbacCacheInvalidationListener {
    fn new(db: DatabaseConnection, durable_state: RbacInvalidationGenerationState) -> Self {
        Self {
            db,
            durable_state,
            tracker: BoundedCacheInvalidationGapTracker::default(),
        }
    }

    async fn read_generation(&self) -> Result<u64> {
        read_rbac_invalidation_generation_for_cache_recovery(&self.db).await
    }

    async fn recover_generation_and_clear(&self) -> Result<u64> {
        let _reconciliation = self.durable_state.lock_reconciliation().await;
        self.recover_generation_and_clear_locked().await
    }

    // Caller holds the shared reconciliation lock; do not reacquire it here.
    async fn recover_generation_and_clear_locked(&self) -> Result<u64> {
        let recovered_through = self.read_generation().await?;
        self.clear_through_locked(recovered_through).await?;
        Ok(recovered_through)
    }

    // Only pass a generation obtained from the owner database while holding
    // the shared reconciliation gate. An event offset is not this evidence.
    async fn clear_through_locked(&self, recovered_through: u64) -> Result<()> {
        invalidate_all_user_permissions_cache().await;
        acknowledge_rbac_recovery(&self.tracker, recovered_through)?;
        self.durable_state
            .record_full_cache_recovery(recovered_through);
        Ok(())
    }

    async fn reconcile_generation_if_advanced(&self) -> Result<Option<u64>> {
        let _reconciliation = self.durable_state.lock_reconciliation().await;
        let recovered_through = self.read_generation().await?;
        let tracker_current = self
            .tracker
            .last_generation(RBAC_PERMISSION_INVALIDATION_CHANNEL);
        let process_current = self.durable_state.current();

        if let Some(current) = process_current {
            if recovered_through < current {
                // A database restore can lower the durable generation. A full
                // cache clear makes the lower value authoritative again.
                invalidate_all_user_permissions_cache().await;
                acknowledge_rbac_recovery(&self.tracker, recovered_through)?;
                self.durable_state
                    .record_full_cache_recovery(recovered_through);
                return Ok(Some(recovered_through));
            }

            if recovered_through == current {
                if tracker_current.is_none_or(|current| current < recovered_through) {
                    acknowledge_rbac_recovery(&self.tracker, recovered_through)?;
                }
                return Ok(None);
            }
        }

        invalidate_all_user_permissions_cache().await;
        acknowledge_rbac_recovery(&self.tracker, recovered_through)?;
        self.durable_state
            .record_full_cache_recovery(recovered_through);
        Ok(Some(recovered_through))
    }

    async fn handle_message(&self, message: CacheInvalidationMessage) -> Result<()> {
        let event = VersionedCacheInvalidation::from_message(&message)
            .map_err(|error| Error::Cache(error.to_string()))?;
        if event.channel != RBAC_PERMISSION_INVALIDATION_CHANNEL {
            return Err(Error::Validation(format!(
                "unexpected RBAC cache invalidation channel {}",
                event.channel
            )));
        }

        let _reconciliation = self.durable_state.lock_reconciliation().await;
        // The durable watchdog can recover to a lower generation after a
        // database restore. A pre-restore tracker offset cannot prove that
        // intervening invalidations in the restored database were applied.
        // Until the durable checkpoint catches up, use full recovery rather
        // than applying or ignoring events based on the old high-water mark.
        if let (Some(tracked), Some(applied)) = (
            self.tracker
                .last_generation(RBAC_PERMISSION_INVALIDATION_CHANNEL),
            self.durable_state.current(),
        ) && tracked > applied
            && event.generation > applied
        {
            self.recover_generation_and_clear_locked().await?;
            return Ok(());
        }

        match self.tracker.observe(&event) {
            CacheInvalidationObservation::InOrder { generation } => {
                // Contiguous transport offsets are not durable authority.
                // A delayed pre-restore event could otherwise acknowledge a
                // generation that has not committed in the current database.
                // A later real change reusing that number would then escape
                // reconciliation. Corroborate even the fast path.
                let durable = self.read_generation().await?;
                if durable != generation
                    || self.durable_state.current() != generation.checked_sub(1)
                {
                    self.clear_through_locked(durable).await?;
                    if durable < generation {
                        return Err(Error::Cache(format!(
                            "durable RBAC invalidation generation {durable} trails received {generation}"
                        )));
                    }
                    return Ok(());
                }
                // The scalar watermark cannot bind a generation to an event
                // target. After restore, a delayed event can match both the
                // durable generation and its predecessor but name the wrong
                // user. Validate the wire key, then fence the whole namespace
                // before acknowledging the global checkpoint.
                parse_rbac_invalidation_target(&event.key)?;
                invalidate_all_user_permissions_cache().await;
                acknowledge_rbac_applied_generation(&self.tracker, generation)?;
                self.durable_state.observe_applied(generation);
            }
            // A duplicate or stale tracker offset may belong to the
            // pre-restore database generation. It is not proof that the
            // current cache has applied that old high-water mark.
            CacheInvalidationObservation::Duplicate { .. }
            | CacheInvalidationObservation::Stale { .. } => {}
            CacheInvalidationObservation::UnverifiedFirst { .. }
            | CacheInvalidationObservation::Gap { .. } => {
                if let Some(current) = self
                    .durable_state
                    .current()
                    .filter(|current| *current >= event.generation)
                {
                    acknowledge_rbac_recovery(&self.tracker, current)?;
                } else {
                    let recovered = self.recover_generation_and_clear_locked().await?;
                    if recovered < event.generation {
                        return Err(Error::Cache(format!(
                            "durable RBAC invalidation generation {recovered} trails received {}",
                            event.generation
                        )));
                    }
                }
            }
        }

        Ok(())
    }
}

#[tracing::instrument(skip(cache), fields(%tenant_id, %user_id, generation))]
pub async fn publish_user_rbac_invalidation(
    cache: &CacheService,
    tenant_id: &Uuid,
    user_id: &Uuid,
    generation: u64,
) -> Result<()> {
    if tenant_id.is_nil() {
        return Err(Error::Validation(
            "RBAC invalidation tenant id must not be nil".to_string(),
        ));
    }
    if user_id.is_nil() {
        return Err(Error::Validation(
            "RBAC invalidation user id must not be nil".to_string(),
        ));
    }
    tracing::debug!(
        %tenant_id,
        %user_id,
        generation,
        "Publishing user RBAC cache invalidation"
    );
    publish_rbac_invalidation(
        cache,
        Some(*tenant_id),
        rbac_invalidation_key(*tenant_id, *user_id),
        generation,
    )
    .await
}

#[tracing::instrument(skip(cache), fields(generation))]
pub async fn publish_all_rbac_invalidation(cache: &CacheService, generation: u64) -> Result<()> {
    tracing::debug!(
        generation,
        "Publishing namespace-wide RBAC cache invalidation"
    );
    publish_rbac_invalidation(
        cache,
        None,
        RBAC_PERMISSION_INVALIDATE_ALL_KEY.to_string(),
        generation,
    )
    .await
}
async fn publish_rbac_invalidation(
    cache: &CacheService,
    tenant_id: Option<Uuid>,
    key: String,
    generation: u64,
) -> Result<()> {
    let fanout: Result<CacheInvalidationOutcome> = async {
        let emitted_at_unix_ms = u64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|error| Error::Cache(error.to_string()))?
                .as_millis(),
        )
        .map_err(|_| Error::Cache("RBAC invalidation timestamp overflow".to_string()))?;
        let record = DurableCacheInvalidationRecord::new(
            Uuid::new_v4(),
            tenant_id,
            RBAC_PERMISSION_INVALIDATION_CHANNEL,
            key.clone(),
            generation,
            emitted_at_unix_ms,
            RBAC_PERMISSION_INVALIDATION_CAUSE,
            None,
        )
        .map_err(|error| Error::Cache(error.to_string()))?;
        cache
            .invalidations()
            .publish_durable(&record)
            .await
            .map_err(|error| Error::Cache(error.to_string()))
    }
    .await;

    let outcome = match fanout {
        Ok(outcome) => outcome,
        Err(error) => {
            tracing::warn!(
                ?tenant_id,
                %key,
                generation,
                %error,
                "RBAC invalidation fan-out deferred to durable generation reconciliation"
            );
            rustok_telemetry::metrics::record_event_error(
                RBAC_PERMISSION_INVALIDATION_CHANNEL,
                "fanout_deferred",
            );
            return Ok(());
        }
    };

    if cache.redis_configuration_present() {
        if !outcome.redis_published {
            tracing::warn!(
                ?tenant_id,
                %key,
                generation,
                "RBAC invalidation publication deferred to durable generation reconciliation"
            );
            rustok_telemetry::metrics::record_event_error(
                RBAC_PERMISSION_INVALIDATION_CHANNEL,
                "redis_publish_deferred",
            );
        }
    } else if outcome.local_subscribers == 0 {
        tracing::warn!(
            ?tenant_id,
            %key,
            generation,
            "Local RBAC invalidation delivery deferred to durable generation reconciliation"
        );
        rustok_telemetry::metrics::record_event_error(
            RBAC_PERMISSION_INVALIDATION_CHANNEL,
            "local_publish_deferred",
        );
    }

    Ok(())
}

async fn run_local_invalidation_worker(
    mut local: LocalCacheInvalidationSubscription,
    listener: RbacCacheInvalidationListener,
) {
    loop {
        match local.recv().await {
            Ok(message) => {
                if let Err(error) = listener.handle_message(message).await {
                    tracing::error!(%error, "Local RBAC cache invalidation apply failed");
                    rustok_telemetry::metrics::record_event_error(
                        RBAC_PERMISSION_INVALIDATION_CHANNEL,
                        "local_apply",
                    );
                }
            }
            Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                tracing::warn!(
                    skipped,
                    "RBAC cache invalidation listener lagged; clearing all permission snapshots"
                );
                if let Err(error) = listener.recover_generation_and_clear().await {
                    tracing::error!(
                        %error,
                        "RBAC cache invalidation recovery after local lag failed"
                    );
                    rustok_telemetry::metrics::record_event_error(
                        RBAC_PERMISSION_INVALIDATION_CHANNEL,
                        "local_recovery",
                    );
                }
            }
            Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                tracing::error!("Local RBAC cache invalidation subscription closed");
                return;
            }
        }
    }
}

async fn run_redis_invalidation_worker(
    cache: CacheService,
    listener: RbacCacheInvalidationListener,
) {
    let ready_listener = listener.clone();
    let handler_listener = listener;
    let result = cache
        .invalidations()
        .consume_subscription_with_ready(
            RBAC_PERMISSION_INVALIDATION_CHANNEL,
            move || {
                let ready_listener = ready_listener.clone();
                async move {
                    if let Err(error) = ready_listener.recover_generation_and_clear().await {
                        tracing::error!(
                            %error,
                            "RBAC cache recovery after Redis subscribe failed"
                        );
                        rustok_telemetry::metrics::record_event_error(
                            RBAC_PERMISSION_INVALIDATION_CHANNEL,
                            "redis_recovery",
                        );
                    }
                }
            },
            move |message| {
                let handler_listener = handler_listener.clone();
                async move {
                    if let Err(error) = handler_listener.handle_message(message).await {
                        tracing::error!(%error, "Redis RBAC cache invalidation apply failed");
                        rustok_telemetry::metrics::record_event_error(
                            RBAC_PERMISSION_INVALIDATION_CHANNEL,
                            "redis_apply",
                        );
                    }
                }
            },
        )
        .await;
    tracing::warn!(?result, "RBAC Redis invalidation subscription stopped");
}

async fn run_reconcile_invalidation_worker(listener: RbacCacheInvalidationListener) {
    let start = tokio::time::Instant::now() + RBAC_PERMISSION_RECONCILE_INTERVAL;
    let mut interval = tokio::time::interval_at(start, RBAC_PERMISSION_RECONCILE_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        match listener.reconcile_generation_if_advanced().await {
            Ok(Some(generation)) => {
                tracing::warn!(generation, "Reconciled missed RBAC cache invalidations");
            }
            Ok(None) => {}
            Err(error) => {
                tracing::error!(%error, "Periodic RBAC cache invalidation reconciliation failed");
                rustok_telemetry::metrics::record_event_error(
                    RBAC_PERMISSION_INVALIDATION_CHANNEL,
                    "periodic_reconciliation",
                );
            }
        }
    }
}

async fn supervise_rbac_invalidation_worker<F, Fut>(
    worker: &'static str,
    restart_reason: &'static str,
    mut worker_factory: F,
    restart_delay: Duration,
) where
    F: FnMut() -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    loop {
        let outcome = AssertUnwindSafe(worker_factory()).catch_unwind().await;
        if outcome.is_err() {
            tracing::error!(
                worker,
                "RBAC cache invalidation worker panicked; restarting"
            );
        } else {
            tracing::error!(worker, "RBAC cache invalidation worker exited; restarting");
        }
        rustok_telemetry::metrics::record_event_error(
            RBAC_PERMISSION_INVALIDATION_CHANNEL,
            restart_reason,
        );
        tokio::time::sleep(restart_delay).await;
    }
}

fn spawn_supervised_rbac_invalidation_worker<F, Fut>(
    worker: &'static str,
    restart_reason: &'static str,
    worker_factory: F,
) -> JoinHandle<()>
where
    F: FnMut() -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    tokio::spawn(supervise_rbac_invalidation_worker(
        worker,
        restart_reason,
        worker_factory,
        RBAC_PERMISSION_WORKER_RESTART_DELAY,
    ))
}

pub async fn start_rbac_cache_invalidation_listener(
    ctx: &ServerRuntimeContext,
    cache: CacheService,
) -> Result<()> {
    tracing::debug!("Starting RBAC cache invalidation listener");
    ctx.shared_insert_if_absent(RbacCacheInvalidationListenerStartLock::default());
    let start_lock = ctx
        .shared_get::<RbacCacheInvalidationListenerStartLock>()
        .ok_or_else(|| Error::Cache("RBAC invalidation start lock is unavailable".to_string()))?;
    let stop = StopHandle::ensure(ctx);
    let Some(_start_guard) = await_worker_startup_or_stop(&stop, start_lock.0.lock()).await else {
        return Ok(());
    };

    if let Some(existing) = ctx.shared_get::<RbacCacheInvalidationListenerHandle>() {
        if existing.is_running() {
            return Ok(());
        }
        tracing::warn!("RBAC cache invalidation runtime stopped; replacing workers");
        existing.abort();
        let tasks = existing.take_tasks();
        for task in &tasks {
            task.abort();
        }
        let Some(()) = await_worker_startup_or_stop(&stop, async {
            for task in tasks {
                if let Err(error) = task.await {
                    if !error.is_cancelled() {
                        tracing::warn!(
                            ?error,
                            "Old RBAC invalidation worker failed while being replaced"
                        );
                    }
                }
            }
        })
        .await
        else {
            return Ok(());
        };
    }

    let durable_state = ensure_rbac_invalidation_generation_state(ctx);
    let listener = RbacCacheInvalidationListener::new(ctx.db_clone(), durable_state);

    // Subscribe before recovery so a local publication cannot fall into the
    // startup gap. The supervisor takes this receiver on its first attempt and
    // creates a fresh subscription on every later restart.
    let initial_local = cache
        .invalidations()
        .subscribe_local_channel(RBAC_PERMISSION_INVALIDATION_CHANNEL);
    let Some(()) = await_worker_startup_or_stop(&stop, async {
        if let Err(error) = listener.recover_generation_and_clear().await {
            tracing::warn!(
                %error,
                "Initial RBAC invalidation recovery is unavailable; durable watchdog will retry"
            );
            rustok_telemetry::metrics::record_event_error(
                RBAC_PERMISSION_INVALIDATION_CHANNEL,
                "startup_recovery_deferred",
            );
        }
    })
    .await
    else {
        return Ok(());
    };

    let first_local = Arc::new(Mutex::new(Some(initial_local)));
    let local_cache = cache.clone();
    let local_listener = listener.clone();
    let local_task =
        spawn_supervised_rbac_invalidation_worker("local", "local_worker_restart", move || {
            let receiver = first_local
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
                .unwrap_or_else(|| {
                    local_cache
                        .invalidations()
                        .subscribe_local_channel(RBAC_PERMISSION_INVALIDATION_CHANNEL)
                });
            run_local_invalidation_worker(receiver, local_listener.clone())
        });

    let redis_task = if cache.redis_client_initialized() {
        let redis_cache = cache.clone();
        let redis_listener = listener.clone();
        Some(spawn_supervised_rbac_invalidation_worker(
            "redis",
            "redis_worker_restart",
            move || run_redis_invalidation_worker(redis_cache.clone(), redis_listener.clone()),
        ))
    } else {
        None
    };

    let reconcile_listener = listener;
    let reconcile_task = spawn_supervised_rbac_invalidation_worker(
        "reconcile",
        "reconcile_worker_restart",
        move || run_reconcile_invalidation_worker(reconcile_listener.clone()),
    );

    let runtime = RbacCacheInvalidationListenerHandle::new(local_task, redis_task, reconcile_task);
    ctx.shared_insert(runtime);
    Ok(())
}

pub(crate) async fn take_listener_tasks_for_shutdown(
    ctx: &ServerRuntimeContext,
) -> Vec<JoinHandle<()>> {
    let start_lock = ctx.shared_get_or_insert_with(RbacCacheInvalidationListenerStartLock::default);
    let _start_guard = match tokio::time::timeout(Duration::from_secs(5), start_lock.0.lock()).await
    {
        Ok(guard) => guard,
        Err(_) => {
            tracing::warn!("Timed out waiting for RBAC invalidation startup during shutdown");
            crate::services::app_lifecycle::record_runtime_shutdown_failure(
                ctx,
                "RBAC cache startup barrier",
            );
            return Vec::new();
        }
    };
    ctx.shared_take::<RbacCacheInvalidationListenerHandle>()
        .map(|listener| listener.take_tasks())
        .unwrap_or_default()
}

fn rbac_invalidation_key(tenant_id: Uuid, user_id: Uuid) -> String {
    format!("{tenant_id}:{user_id}")
}

fn parse_rbac_invalidation_target(value: &str) -> Result<RbacInvalidationTarget> {
    let value = value.trim();
    if value == RBAC_PERMISSION_INVALIDATE_ALL_KEY {
        return Ok(RbacInvalidationTarget::All);
    }
    let (tenant_id, user_id) = parse_rbac_invalidation_key(value)?;
    Ok(RbacInvalidationTarget::User { tenant_id, user_id })
}

fn parse_rbac_invalidation_key(value: &str) -> Result<(Uuid, Uuid)> {
    let (tenant_id, user_id) = value
        .split_once(':')
        .ok_or_else(|| Error::Validation("malformed RBAC cache invalidation key".to_string()))?;
    let tenant_id = Uuid::parse_str(tenant_id.trim())
        .map_err(|_| Error::Validation("invalid RBAC invalidation tenant id".to_string()))?;
    let user_id = Uuid::parse_str(user_id.trim())
        .map_err(|_| Error::Validation("invalid RBAC invalidation user id".to_string()))?;
    if tenant_id.is_nil() {
        return Err(Error::Validation(
            "nil RBAC invalidation tenant id".to_string(),
        ));
    }
    if user_id.is_nil() {
        return Err(Error::Validation(
            "nil RBAC invalidation user id".to_string(),
        ));
    }
    Ok((tenant_id, user_id))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::{
        RBAC_PERMISSION_INVALIDATE_ALL_KEY, RBAC_PERMISSION_INVALIDATION_CHANNEL,
        RbacCacheInvalidationListener, RbacCacheInvalidationListenerHandle, RbacInvalidationTarget,
        acknowledge_rbac_applied_generation, acknowledge_rbac_recovery,
        parse_rbac_invalidation_key, parse_rbac_invalidation_target,
        publish_user_rbac_invalidation, rbac_invalidation_key, supervise_rbac_invalidation_worker,
    };
    use crate::services::rbac_invalidation_generation::RbacInvalidationGenerationState;
    use rustok_cache::{
        BoundedCacheInvalidationGapTracker, CacheService, VersionedCacheInvalidation,
    };
    use sea_orm::Database;
    use uuid::Uuid;

    #[tokio::test]
    async fn invalidation_publisher_targets_the_supplied_cache_owner() {
        let first_cache = CacheService::from_url(None);
        let second_cache = CacheService::from_url(None);
        let mut first_receiver = first_cache
            .invalidations()
            .subscribe_local_channel(RBAC_PERMISSION_INVALIDATION_CHANNEL);
        let mut second_receiver = second_cache
            .invalidations()
            .subscribe_local_channel(RBAC_PERMISSION_INVALIDATION_CHANNEL);
        let tenant_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();

        publish_user_rbac_invalidation(&first_cache, &tenant_id, &user_id, 7)
            .await
            .expect("publish through the explicitly supplied cache owner");

        let message = tokio::time::timeout(Duration::from_secs(1), first_receiver.recv())
            .await
            .expect("the selected cache owner should receive the invalidation")
            .expect("the selected cache receiver should remain open");
        assert_eq!(message.key, rbac_invalidation_key(tenant_id, user_id));
        assert!(
            tokio::time::timeout(Duration::from_millis(20), second_receiver.recv())
                .await
                .is_err(),
            "an independent cache owner must not receive another runtime's invalidation"
        );
    }

    #[test]
    fn rbac_invalidation_key_round_trips() {
        let tenant_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        assert_eq!(
            parse_rbac_invalidation_target(&rbac_invalidation_key(tenant_id, user_id)).unwrap(),
            RbacInvalidationTarget::User { tenant_id, user_id }
        );
    }

    #[test]
    fn namespace_wide_invalidation_key_is_explicit() {
        assert_eq!(
            parse_rbac_invalidation_target(RBAC_PERMISSION_INVALIDATE_ALL_KEY).unwrap(),
            RbacInvalidationTarget::All
        );
    }

    #[test]
    fn malformed_rbac_invalidation_key_is_rejected() {
        assert!(parse_rbac_invalidation_key("not-a-pair").is_err());
        assert!(parse_rbac_invalidation_key("invalid:also-invalid").is_err());
        assert!(
            parse_rbac_invalidation_key(&format!("{}:{}", Uuid::nil(), Uuid::new_v4())).is_err()
        );
        assert!(
            parse_rbac_invalidation_key(&format!("{}:{}", Uuid::new_v4(), Uuid::nil())).is_err()
        );
    }

    #[tokio::test]
    async fn publish_user_rbac_invalidation_rejects_nil_uuids() {
        let cache = rustok_cache::CacheService::from_url(None);
        assert!(
            publish_user_rbac_invalidation(&cache, &Uuid::nil(), &Uuid::new_v4(), 1)
                .await
                .is_err()
        );
        assert!(
            publish_user_rbac_invalidation(&cache, &Uuid::new_v4(), &Uuid::nil(), 1)
                .await
                .is_err()
        );
    }

    #[test]
    fn rbac_invalidation_key_with_whitespace_is_trimmed() {
        let tenant_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        let padded = format!("  {tenant_id}  :  {user_id}  ");
        assert_eq!(
            parse_rbac_invalidation_target(&padded).unwrap(),
            RbacInvalidationTarget::User { tenant_id, user_id }
        );
        assert_eq!(
            parse_rbac_invalidation_target("  *  ").unwrap(),
            RbacInvalidationTarget::All
        );
    }

    #[test]
    fn superseded_rbac_acknowledgements_are_safe_noops() {
        let tracker = BoundedCacheInvalidationGapTracker::default();
        tracker
            .seed(RBAC_PERMISSION_INVALIDATION_CHANNEL, 7)
            .unwrap();

        acknowledge_rbac_applied_generation(&tracker, 6).unwrap();
        acknowledge_rbac_recovery(&tracker, 6).unwrap();

        assert_eq!(
            tracker.last_generation(RBAC_PERMISSION_INVALIDATION_CHANNEL),
            Some(7)
        );
    }

    #[tokio::test]
    async fn duplicate_and_stale_offsets_do_not_restore_a_pre_restore_checkpoint() {
        use sea_orm::ConnectionTrait;

        // This listener fixture models a restored checkpoint directly.
        // Production migrations may advance the initial watermark at cutover.
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE rbac_invalidation_state (scope TEXT PRIMARY KEY, generation BIGINT NOT NULL);
             INSERT INTO rbac_invalidation_state VALUES ('permissions', 2)",
        )
        .await
        .unwrap();
        let durable_state = RbacInvalidationGenerationState::default();
        durable_state.observe_applied(5);
        let listener = RbacCacheInvalidationListener::new(db, durable_state.clone());
        listener
            .tracker
            .seed(RBAC_PERMISSION_INVALIDATION_CHANNEL, 5)
            .unwrap();

        durable_state.record_full_cache_recovery(2);
        // Even the apparently contiguous next event (6) cannot advance the
        // checkpoint based on a tracker from the previous database epoch.
        for generation in [5, 4, 6] {
            let message = VersionedCacheInvalidation::new(
                RBAC_PERMISSION_INVALIDATION_CHANNEL,
                RBAC_PERMISSION_INVALIDATE_ALL_KEY,
                generation,
                1,
            )
            .unwrap()
            .to_message()
            .unwrap();
            listener.handle_message(message).await.unwrap();
        }

        assert_eq!(
            durable_state.current(),
            Some(2),
            "old tracker offsets must not move a post-restore cache checkpoint forward"
        );
    }

    #[tokio::test]
    async fn listener_waits_for_shared_reconciliation_before_acknowledging() {
        use sea_orm::ConnectionTrait;

        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE rbac_invalidation_state (scope TEXT PRIMARY KEY, generation BIGINT NOT NULL);
             INSERT INTO rbac_invalidation_state VALUES ('permissions', 6)",
        ).await.unwrap();
        let state = RbacInvalidationGenerationState::default();
        state.observe_applied(5);
        let listener = RbacCacheInvalidationListener::new(db, state.clone());
        listener
            .tracker
            .seed(RBAC_PERMISSION_INVALIDATION_CHANNEL, 5)
            .unwrap();
        let message = VersionedCacheInvalidation::new(
            RBAC_PERMISSION_INVALIDATION_CHANNEL,
            RBAC_PERMISSION_INVALIDATE_ALL_KEY,
            6,
            1,
        )
        .unwrap()
        .to_message()
        .unwrap();

        let held = state.lock_reconciliation().await;
        let mut applying = Box::pin(listener.handle_message(message));
        assert!(
            tokio::time::timeout(Duration::from_millis(10), applying.as_mut())
                .await
                .is_err(),
            "event application must wait for another recovery to finish"
        );
        assert_eq!(state.current(), Some(5));
        drop(held);
        applying.await.unwrap();
        assert_eq!(state.current(), Some(6));
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn contiguous_future_event_cannot_hide_a_later_real_generation() {
        use crate::services::rbac_runtime::MokaPermissionCache;
        use rustok_api::Permission;
        use rustok_rbac::PermissionCache;
        use sea_orm::ConnectionTrait;

        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE rbac_invalidation_state (scope TEXT PRIMARY KEY, generation BIGINT NOT NULL);
             INSERT INTO rbac_invalidation_state VALUES ('permissions', 5)",
        ).await.unwrap();
        let state = RbacInvalidationGenerationState::default();
        state.observe_applied(5);
        let listener = RbacCacheInvalidationListener::new(db.clone(), state.clone());
        listener
            .tracker
            .seed(RBAC_PERMISSION_INVALIDATION_CHANNEL, 5)
            .unwrap();
        let tenant = Uuid::new_v4();
        let user = Uuid::new_v4();
        let cache = MokaPermissionCache;
        cache
            .insert(&tenant, &user, vec![Permission::USERS_READ])
            .await;

        // A pre-restore notification for a different subject looks contiguous.
        let message = VersionedCacheInvalidation::new(
            RBAC_PERMISSION_INVALIDATION_CHANNEL,
            rbac_invalidation_key(tenant, Uuid::new_v4()),
            6,
            1,
        )
        .unwrap()
        .to_message()
        .unwrap();
        assert!(listener.handle_message(message).await.is_err());
        assert_eq!(state.current(), Some(5));
        assert_eq!(
            listener
                .tracker
                .last_generation(RBAC_PERMISSION_INVALIDATION_CHANNEL),
            Some(5)
        );
        assert!(cache.get(&tenant, &user).await.is_none());

        // A fresh cache fill followed by a new committed generation 6 must
        // still be cleared even when that mutation's event never arrives.
        cache
            .insert(&tenant, &user, vec![Permission::USERS_READ])
            .await;
        db.execute_unprepared(
            "UPDATE rbac_invalidation_state SET generation = 6 WHERE scope = 'permissions'",
        )
        .await
        .unwrap();
        assert_eq!(
            listener.reconcile_generation_if_advanced().await.unwrap(),
            Some(6)
        );
        assert_eq!(state.current(), Some(6));
        assert!(cache.get(&tenant, &user).await.is_none());
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn contiguous_reused_generation_clears_actual_subject() {
        use crate::services::rbac_runtime::{MokaPermissionCache, request_authority_epoch};
        use rustok_api::Permission;
        use rustok_rbac::PermissionCache;
        use sea_orm::ConnectionTrait;

        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE rbac_invalidation_state (scope TEXT PRIMARY KEY, generation BIGINT NOT NULL);
             INSERT INTO rbac_invalidation_state VALUES ('permissions', 5)",
        )
        .await
        .unwrap();
        let state = RbacInvalidationGenerationState::default();
        state.record_full_cache_recovery(5);
        let listener = RbacCacheInvalidationListener::new(db.clone(), state.clone());
        listener
            .tracker
            .seed(RBAC_PERMISSION_INVALIDATION_CHANNEL, 5)
            .unwrap();

        let tenant = Uuid::new_v4();
        let actual_subject = Uuid::new_v4();
        let cache = MokaPermissionCache;
        // The targeted cache epoch is striped. Select an unrelated stripe
        // through the invalidation behavior so a collision cannot make the
        // former targeted implementation accidentally pass this regression.
        let mut stale_subject = None;
        for _ in 0..128 {
            let candidate = Uuid::new_v4();
            if candidate == actual_subject {
                continue;
            }
            let before = request_authority_epoch(tenant, actual_subject).unwrap();
            cache.invalidate(&tenant, &candidate).await;
            if request_authority_epoch(tenant, actual_subject) == Some(before) {
                stale_subject = Some(candidate);
                break;
            }
        }
        let stale_subject = stale_subject.expect("an unrelated cache epoch stripe");
        cache
            .insert(&tenant, &actual_subject, vec![Permission::USERS_READ])
            .await;
        let old_epoch = request_authority_epoch(tenant, actual_subject).unwrap();
        assert!(cache.get(&tenant, &actual_subject).await.is_some());

        // The restored database has reused generation 6 for another subject.
        // Its own notification is lost; only the old notification is delivered.
        db.execute_unprepared(
            "UPDATE rbac_invalidation_state SET generation = 6 WHERE scope = 'permissions'",
        )
        .await
        .unwrap();
        let message = VersionedCacheInvalidation::new(
            RBAC_PERMISSION_INVALIDATION_CHANNEL,
            rbac_invalidation_key(tenant, stale_subject),
            6,
            1,
        )
        .unwrap()
        .to_message()
        .unwrap();
        listener.handle_message(message).await.unwrap();

        assert_eq!(state.current(), Some(6));
        assert_eq!(
            listener
                .tracker
                .last_generation(RBAC_PERMISSION_INVALIDATION_CHANNEL),
            Some(6)
        );
        assert!(cache.get(&tenant, &actual_subject).await.is_none());
        assert_ne!(
            request_authority_epoch(tenant, actual_subject),
            Some(old_epoch)
        );
        assert!(
            !cache
                .insert_if_current(
                    &tenant,
                    &actual_subject,
                    old_epoch,
                    vec![Permission::USERS_READ]
                )
                .await,
            "a pre-recovery fill must not be admitted"
        );
        assert_eq!(
            listener.reconcile_generation_if_advanced().await.unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn watchdog_checkpoint_seeds_unverified_listener_without_database_recovery() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let durable_state = RbacInvalidationGenerationState::default();
        durable_state.observe_applied(5);
        let listener = RbacCacheInvalidationListener::new(db, durable_state);
        let message = VersionedCacheInvalidation::new(
            RBAC_PERMISSION_INVALIDATION_CHANNEL,
            RBAC_PERMISSION_INVALIDATE_ALL_KEY,
            5,
            1,
        )
        .unwrap()
        .to_message()
        .unwrap();

        listener.handle_message(message).await.unwrap();

        assert_eq!(
            listener
                .tracker
                .last_generation(RBAC_PERMISSION_INVALIDATION_CHANNEL),
            Some(5)
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn failed_durable_recovery_clears_permissions_without_advancing_checkpoint() {
        use crate::services::rbac_runtime::MokaPermissionCache;
        use rustok_api::Permission;
        use rustok_rbac::PermissionCache;

        // No generation table: both the gap recovery and periodic reconciliation
        // must return an error without keeping an unverified permission snapshot.
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let state = RbacInvalidationGenerationState::default();
        state.observe_applied(5);
        let listener = RbacCacheInvalidationListener::new(db, state.clone());
        listener
            .tracker
            .seed(RBAC_PERMISSION_INVALIDATION_CHANNEL, 5)
            .unwrap();
        let cache = MokaPermissionCache;
        let tenant_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();

        for path in 0..3 {
            cache
                .insert(&tenant_id, &user_id, vec![Permission::USERS_READ])
                .await;
            let (cached, old_token) = cache.lookup(&tenant_id, &user_id).await.into_parts();
            assert_eq!(cached, Some(vec![Permission::USERS_READ]));
            match path {
                0 => assert!(listener.recover_generation_and_clear().await.is_err()),
                1 => assert!(listener.reconcile_generation_if_advanced().await.is_err()),
                _ => {
                    let message = VersionedCacheInvalidation::new(
                        RBAC_PERMISSION_INVALIDATION_CHANNEL,
                        RBAC_PERMISSION_INVALIDATE_ALL_KEY,
                        6,
                        1,
                    )
                    .unwrap()
                    .to_message()
                    .unwrap();
                    assert!(listener.handle_message(message).await.is_err());
                }
            }
            assert!(cache.get(&tenant_id, &user_id).await.is_none());
            assert!(
                !cache
                    .insert_if_current(
                        &tenant_id,
                        &user_id,
                        old_token,
                        vec![Permission::USERS_READ],
                    )
                    .await,
                "a pre-failure permission fill must not be admitted"
            );
            assert_eq!(state.current(), Some(5));
            assert_eq!(
                listener
                    .tracker
                    .last_generation(RBAC_PERMISSION_INVALIDATION_CHANNEL),
                Some(5),
            );
        }
    }

    #[tokio::test]
    async fn listener_handle_reports_terminal_workers() {
        let local = tokio::spawn(async { std::future::pending::<()>().await });
        let reconcile = tokio::spawn(async { std::future::pending::<()>().await });
        let handle = RbacCacheInvalidationListenerHandle::new(local, None, reconcile);
        assert!(handle.is_running());
        handle.abort_local();
        tokio::task::yield_now().await;
        assert!(!handle.is_running());
        handle.abort();
    }

    #[tokio::test]
    async fn invalidation_worker_supervisor_restarts_after_panic() {
        let attempts = Arc::new(AtomicUsize::new(0));
        let worker_attempts = attempts.clone();
        let supervisor = tokio::spawn(supervise_rbac_invalidation_worker(
            "test",
            "test_worker_restart",
            move || {
                let attempt = worker_attempts.fetch_add(1, Ordering::SeqCst);
                async move {
                    if attempt == 0 {
                        panic!("invalidation worker regression fixture");
                    }
                    std::future::pending::<()>().await;
                }
            },
            Duration::from_millis(1),
        ));

        tokio::time::timeout(Duration::from_secs(1), async {
            while attempts.load(Ordering::SeqCst) < 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("invalidation worker supervisor should restart the worker");
        supervisor.abort();
    }
}
