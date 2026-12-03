use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use futures_util::FutureExt;
use rustok_telemetry::rbac_invalidation_metrics;
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction};
use tokio::task::JoinHandle;

use crate::error::{Error, Result};
use crate::services::rbac_runtime::invalidate_all_user_permissions_cache;
use crate::services::server_runtime_context::ServerRuntimeContext;
use crate::services::stop_handle::{StopHandle, await_worker_startup_or_stop, run_until_stopped};

pub(crate) const RBAC_DURABLE_GENERATION_CHANNEL: &str = "rbac.permissions.durable_generation.v1";
const RBAC_DURABLE_GENERATION_RECONCILE_INTERVAL: Duration = Duration::from_secs(5);
const RBAC_DURABLE_GENERATION_WATCHDOG_RESTART_DELAY: Duration = Duration::from_secs(1);

struct AbortOnDropWatchdogTask {
    task: std::sync::Mutex<Option<JoinHandle<()>>>,
}

impl AbortOnDropWatchdogTask {
    fn abort(&self) {
        if let Some(task) = self
            .task
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            task.abort();
        }
        rbac_invalidation_metrics::set_watchdog_running(false);
    }

    fn take_task(&self) -> Option<JoinHandle<()>> {
        self.task
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
}

impl Drop for AbortOnDropWatchdogTask {
    fn drop(&mut self) {
        self.abort();
    }
}

#[derive(Clone)]
pub struct RbacInvalidationGenerationWatchdogHandle(Arc<AbortOnDropWatchdogTask>);

impl RbacInvalidationGenerationWatchdogHandle {
    #[cfg(test)]
    pub(crate) fn for_shutdown_test() -> (Self, Vec<tokio::task::AbortHandle>) {
        let task = tokio::spawn(std::future::pending());
        let tasks = vec![task.abort_handle()];
        (Self::new(task), tasks)
    }

    fn new(task: JoinHandle<()>) -> Self {
        Self(Arc::new(AbortOnDropWatchdogTask {
            task: std::sync::Mutex::new(Some(task)),
        }))
    }

    pub fn is_running(&self) -> bool {
        self.0
            .task
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .is_some_and(|task| !task.is_finished())
    }

    #[cfg(test)]
    pub(crate) fn abort(&self) {
        self.0.abort();
    }

    pub(crate) fn take_task(&self) -> Option<JoinHandle<()>> {
        let task = self.0.take_task();
        rbac_invalidation_metrics::set_watchdog_running(false);
        task
    }
}

#[derive(Clone, Default)]
struct RbacInvalidationGenerationWatchdogStartLock(Arc<tokio::sync::Mutex<()>>);

#[derive(Clone, Default)]
pub(crate) struct RbacInvalidationGenerationState(
    Arc<RwLock<Option<u64>>>,
    Arc<tokio::sync::Mutex<()>>,
);

impl RbacInvalidationGenerationState {
    /// Serialize checkpoint reads, cache invalidation and acknowledgement across
    /// the local/Redis consumers, reconciliation worker and durable watchdog.
    pub(crate) async fn lock_reconciliation(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.1.lock().await
    }

    pub(crate) fn current(&self) -> Option<u64> {
        *self
            .0
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Record an incrementally applied generation. Stale or duplicate event
    /// observations never lower the local checkpoint.
    pub(crate) fn observe_applied(&self, generation: u64) -> u64 {
        let mut current = self
            .0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match *current {
            Some(existing) if existing >= generation => existing,
            _ => {
                *current = Some(generation);
                generation
            }
        }
    }

    /// Record the durable generation covered by a completed full cache clear.
    ///
    /// Unlike an incremental event, a full recovery is authoritative after a
    /// database restore and may move the checkpoint backwards.
    pub(crate) fn record_full_cache_recovery(&self, generation: u64) {
        *self
            .0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(generation);
    }
}

pub(crate) fn ensure_rbac_invalidation_generation_state(
    ctx: &ServerRuntimeContext,
) -> RbacInvalidationGenerationState {
    if let Some(existing) = ctx.shared_get::<RbacInvalidationGenerationState>() {
        existing
    } else {
        let candidate = RbacInvalidationGenerationState::default();
        if ctx.shared_insert_if_absent(candidate.clone()) {
            candidate
        } else {
            ctx.shared_get::<RbacInvalidationGenerationState>()
                .unwrap_or(candidate)
        }
    }
}

pub(crate) async fn reserve_rbac_invalidation_generation(db: &DatabaseTransaction) -> Result<u64> {
    rustok_rbac::reserve_permission_invalidation_generation(db)
        .await
        .map_err(reservation_error)
}

pub(crate) async fn flush_rbac_static_relation_generation(db: &DatabaseTransaction) -> Result<u64> {
    rustok_rbac::flush_static_relation_invalidation_generation(db)
        .await
        .map_err(reservation_error)
}

// Preserve the driver error until the transaction owner decides whether a
// complete rollback and fresh attempt are safe. Recovery reads retain their
// existing cache diagnostic contract and never enter the write retry path.
fn reservation_error(error: rustok_rbac::RbacInvalidationGenerationError) -> Error {
    match error {
        rustok_rbac::RbacInvalidationGenerationError::Database(error) => Error::Database(error),
        other => Error::Cache(other.to_string()),
    }
}

pub(crate) async fn read_rbac_invalidation_generation<C>(db: &C) -> Result<u64>
where
    C: ConnectionTrait,
{
    rustok_rbac::read_permission_invalidation_generation(db)
        .await
        .map_err(|error| Error::Cache(error.to_string()))
}

/// A failed durable read cannot establish that cached permission snapshots
/// are still current. Fence the cache even when no generation can be
/// acknowledged. Callers hold the runtime reconciliation gate.
pub(crate) async fn read_rbac_invalidation_generation_for_cache_recovery(
    db: &DatabaseConnection,
) -> Result<u64> {
    match read_rbac_invalidation_generation(db).await {
        Ok(generation) => Ok(generation),
        Err(error) => {
            invalidate_all_user_permissions_cache().await;
            rbac_invalidation_metrics::record_full_clear("generation_read_failed");
            Err(error)
        }
    }
}

async fn run_rbac_invalidation_generation_watchdog(
    db: DatabaseConnection,
    state: RbacInvalidationGenerationState,
) {
    rbac_invalidation_metrics::set_watchdog_running(true);
    let mut interval = tokio::time::interval(RBAC_DURABLE_GENERATION_RECONCILE_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        interval.tick().await;
        let _reconciliation = state.lock_reconciliation().await;
        match read_rbac_invalidation_generation_for_cache_recovery(&db).await {
            Ok(generation) => {
                let applied_before = state.current();
                rbac_invalidation_metrics::update_generations(generation, applied_before);
                match applied_before {
                    Some(current) if generation == current => {}
                    Some(current) if generation < current => {
                        tracing::error!(
                            previous = current,
                            current = generation,
                            "Durable RBAC invalidation generation regressed; clearing all permission snapshots"
                        );
                        rustok_telemetry::metrics::record_event_error(
                            RBAC_DURABLE_GENERATION_CHANNEL,
                            "generation_regressed",
                        );
                        rbac_invalidation_metrics::record_recovery("generation_regressed");
                        rbac_invalidation_metrics::record_full_clear("generation_regressed");
                        invalidate_all_user_permissions_cache().await;
                        state.record_full_cache_recovery(generation);
                        rbac_invalidation_metrics::update_generations(generation, state.current());
                    }
                    previous => {
                        let reason = if previous.is_some() {
                            "generation_advanced"
                        } else {
                            "initial_sync"
                        };
                        if let Some(previous) = previous {
                            tracing::warn!(
                                previous,
                                current = generation,
                                "Reconciled RBAC permission snapshots from durable database generation"
                            );
                        } else {
                            tracing::info!(
                                generation,
                                "Durable RBAC invalidation generation became available"
                            );
                        }
                        rbac_invalidation_metrics::record_recovery(reason);
                        rbac_invalidation_metrics::record_full_clear(reason);
                        invalidate_all_user_permissions_cache().await;
                        state.record_full_cache_recovery(generation);
                        rbac_invalidation_metrics::update_generations(generation, state.current());
                    }
                }
            }
            Err(error) if state.current().is_none() && is_missing_generation_state(&error) => {
                tracing::debug!(
                    "Durable RBAC invalidation state is not installed yet; watchdog will retry"
                );
            }
            Err(_) => {
                tracing::error!(
                    error_code = "rbac_generation_read_failed",
                    "Failed to read durable RBAC invalidation generation; cleared permission snapshots"
                );
                rustok_telemetry::metrics::record_event_error(
                    RBAC_DURABLE_GENERATION_CHANNEL,
                    "generation_read",
                );
                rbac_invalidation_metrics::record_database_read_error();
            }
        }
    }
}

async fn supervise_rbac_invalidation_generation_watchdog<F, Fut>(
    mut worker_factory: F,
    restart_delay: Duration,
) where
    F: FnMut() -> Fut + Send,
    Fut: Future<Output = ()> + Send,
{
    loop {
        let outcome = AssertUnwindSafe(worker_factory()).catch_unwind().await;
        let reason = if outcome.is_err() {
            tracing::error!("Durable RBAC invalidation generation watchdog panicked; restarting");
            "panic"
        } else {
            tracing::error!(
                "Durable RBAC invalidation generation watchdog exited unexpectedly; restarting"
            );
            "unexpected_exit"
        };
        rbac_invalidation_metrics::set_watchdog_running(false);
        rbac_invalidation_metrics::record_watchdog_restart(reason);
        rustok_telemetry::metrics::record_event_error(
            RBAC_DURABLE_GENERATION_CHANNEL,
            "watchdog_restart",
        );
        tokio::time::sleep(restart_delay).await;
    }
}

fn spawn_rbac_invalidation_generation_watchdog(
    db: DatabaseConnection,
    state: RbacInvalidationGenerationState,
    stop_rx: tokio::sync::watch::Receiver<bool>,
) -> JoinHandle<()> {
    rbac_invalidation_metrics::set_watchdog_running(true);
    tokio::spawn(async move {
        run_until_stopped(
            stop_rx,
            supervise_rbac_invalidation_generation_watchdog(
                move || run_rbac_invalidation_generation_watchdog(db.clone(), state.clone()),
                RBAC_DURABLE_GENERATION_WATCHDOG_RESTART_DELAY,
            ),
        )
        .await;
        rbac_invalidation_metrics::set_watchdog_running(false);
    })
}

/// Poll the database source of truth so missed Redis/PubSub delivery can never
/// keep a replica on stale authorization snapshots indefinitely.
///
/// The worker is allowed to start before installation migrations complete. It
/// remains dormant while the generation table is absent, then establishes a
/// fail-safe cache baseline as soon as the migration becomes visible.
pub async fn start_rbac_invalidation_generation_watchdog(ctx: &ServerRuntimeContext) -> Result<()> {
    ctx.shared_insert_if_absent(RbacInvalidationGenerationWatchdogStartLock::default());
    let start_lock = ctx
        .shared_get::<RbacInvalidationGenerationWatchdogStartLock>()
        .ok_or_else(|| {
            Error::Cache("RBAC durable generation watchdog start lock is unavailable".to_string())
        })?;
    // Shutdown may already be waiting to take the registered JoinHandle.
    // Do not queue another watchdog initializer behind a holder when stop
    // has been broadcast; the actual spawn/publish remains under the mutex.
    let stop = StopHandle::ensure(ctx);
    let Some(_start_guard) = await_worker_startup_or_stop(&stop, start_lock.0.lock()).await else {
        return Ok(());
    };

    if let Some(existing) = ctx.shared_get::<RbacInvalidationGenerationWatchdogHandle>() {
        if existing.is_running() {
            rbac_invalidation_metrics::set_watchdog_running(true);
            return Ok(());
        }
        rbac_invalidation_metrics::set_watchdog_running(false);
        rbac_invalidation_metrics::record_watchdog_restart("runtime_replaced");
        tracing::warn!("Durable RBAC invalidation generation watchdog stopped; replacing runtime");
        if let Some(task) = existing.take_task() {
            // A completed worker may still need a join for error accounting.
            // Keep the replacement's admission interruptible by host stop.
            let Some(result) = await_worker_startup_or_stop(&stop, task).await else {
                return Ok(());
            };
            if let Err(error) = result {
                if !error.is_cancelled() {
                    tracing::warn!(
                        ?error,
                        "Old RBAC generation watchdog failed while being replaced"
                    );
                }
            }
        }
    }

    let state = ensure_rbac_invalidation_generation_state(ctx);
    let task = spawn_rbac_invalidation_generation_watchdog(ctx.db_clone(), state, stop.subscribe());
    ctx.shared_insert(RbacInvalidationGenerationWatchdogHandle::new(task));
    Ok(())
}

pub(crate) async fn take_watchdog_task_for_shutdown(
    ctx: &ServerRuntimeContext,
) -> Option<JoinHandle<()>> {
    let start_lock =
        ctx.shared_get_or_insert_with(RbacInvalidationGenerationWatchdogStartLock::default);
    let _start_guard =
        match tokio::time::timeout(std::time::Duration::from_secs(5), start_lock.0.lock()).await {
            Ok(guard) => guard,
            Err(_) => {
                crate::services::app_lifecycle::record_runtime_shutdown_failure(
                    ctx,
                    "RBAC generation startup barrier",
                );
                tracing::warn!(
                    "Timed out waiting for RBAC generation watchdog startup during shutdown"
                );
                return None;
            }
        };
    ctx.shared_take::<RbacInvalidationGenerationWatchdogHandle>()
        .and_then(|watchdog| watchdog.take_task())
}

fn is_missing_generation_state(error: &Error) -> bool {
    let message = error.to_string().to_ascii_lowercase();
    // Only absence of OUR generation table may be tolerated on a pre-migration
    // host. Require a table/relation diagnostic so a missing column or another
    // schema error cannot leave RBAC recovery dormant.
    message.contains("rbac_invalidation_state")
        && (message.contains("no such table")
            || message.contains("undefinedtable")
            || (message.contains("relation") && message.contains("does not exist"))
            || (message.contains("table '")
                && (message.contains("does not exist") || message.contains("doesn't exist"))))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::{
        RbacInvalidationGenerationState, RbacInvalidationGenerationWatchdogHandle,
        RbacInvalidationGenerationWatchdogStartLock, is_missing_generation_state,
        read_rbac_invalidation_generation, reserve_rbac_invalidation_generation,
        start_rbac_invalidation_generation_watchdog,
        supervise_rbac_invalidation_generation_watchdog,
    };
    use crate::error::Error;
    use rustok_migrations::SqliteTestMigrator as Migrator;
    use rustok_test_utils::db::setup_test_db_with_migrations;
    use sea_orm::TransactionTrait;

    #[test]
    fn applied_generation_state_is_monotonic_until_full_recovery_resets_a_database_epoch() {
        let state = RbacInvalidationGenerationState::default();
        assert_eq!(state.current(), None);
        assert_eq!(state.observe_applied(4), 4);
        assert_eq!(state.observe_applied(3), 4);
        assert_eq!(state.observe_applied(5), 5);

        state.record_full_cache_recovery(2);
        assert_eq!(state.current(), Some(2));
        assert_eq!(state.observe_applied(3), 3);
        assert_eq!(state.observe_applied(4), 4);
        assert_eq!(state.observe_applied(5), 5);
        assert_eq!(state.current(), Some(5));
    }

    #[test]
    fn reservation_preserves_database_error_without_classifying_text() {
        let error =
            super::reservation_error(rustok_rbac::RbacInvalidationGenerationError::Database(
                sea_orm::DbErr::Custom("55P03".into()),
            ));
        let Error::Database(error) = error else {
            panic!("reservation must preserve the database error");
        };
        assert_eq!(
            rustok_core::resilience::retry::PostgresTransactionConflict::classify(
                sea_orm::DbBackend::Postgres,
                &error,
            ),
            None
        );
        assert!(matches!(
            super::reservation_error(
                rustok_rbac::RbacInvalidationGenerationError::MissingOrExhausted
            ),
            Error::Cache(_)
        ));
    }

    #[test]
    fn missing_generation_table_errors_are_recognized_for_pre_install_boot() {
        assert!(is_missing_generation_state(&Error::Cache(
            "no such table: rbac_invalidation_state".to_string()
        )));
        assert!(is_missing_generation_state(&Error::Cache(
            "relation rbac_invalidation_state does not exist".to_string()
        )));
        assert!(!is_missing_generation_state(&Error::Cache(
            "connection refused".to_string()
        )));
        assert!(!is_missing_generation_state(&Error::Cache(
            "no such table: unrelated_authorization_state".to_string()
        )));
        assert!(!is_missing_generation_state(&Error::Cache(
            "relation public.unrelated_authorization_state does not exist".to_string()
        )));
        assert!(!is_missing_generation_state(&Error::Cache(
            "Database error: undefinedTable on unrelated_authorization_state".to_string()
        )));
        assert!(is_missing_generation_state(&Error::Cache(
            "Database error: undefinedTable on rbac_invalidation_state".to_string()
        )));
        assert!(is_missing_generation_state(&Error::Cache(
            "Table 'rustok.rbac_invalidation_state' doesn't exist".to_string()
        )));
        assert!(!is_missing_generation_state(&Error::Cache(
            "column rbac_invalidation_state does not exist".to_string()
        )));
    }

    #[tokio::test]
    async fn watchdog_start_does_not_wait_for_a_busy_lock_after_shutdown() {
        use crate::common::settings::RustokSettings;
        use crate::services::app_lifecycle::StopHandle;

        let ctx = super::ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let start_lock =
            ctx.shared_get_or_insert_with(RbacInvalidationGenerationWatchdogStartLock::default);
        let held = start_lock.0.lock().await;
        let starter_ctx = ctx.clone();
        let starter =
            tokio::spawn(
                async move { start_rbac_invalidation_generation_watchdog(&starter_ctx).await },
            );

        // The start call has to contend for the lock; shutdown's signal
        // must release its pending admission rather than waiting for us.
        tokio::task::yield_now().await;
        StopHandle::ensure(&ctx).stop().await;
        assert!(
            tokio::time::timeout(Duration::from_secs(1), starter)
                .await
                .expect("shutdown releases the waiting watchdog starter")
                .expect("starter task joins")
                .is_ok()
        );
        assert!(!ctx.shared_contains::<RbacInvalidationGenerationWatchdogHandle>());
        drop(held);
    }

    #[tokio::test]
    async fn durable_generation_watchdog_does_not_start_after_stop() {
        use crate::services::stop_handle::StopHandle;

        let (stop, stop_rx) = StopHandle::new();
        stop.stop().await;
        let task = super::spawn_rbac_invalidation_generation_watchdog(
            sea_orm::DatabaseConnection::default(),
            RbacInvalidationGenerationState::default(),
            stop_rx,
        );
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("stopped watchdog exits before polling the database")
            .expect("watchdog wrapper joins");
    }

    #[tokio::test]
    async fn watchdog_start_does_not_publish_after_existing_stop_signal() {
        use crate::common::settings::RustokSettings;
        use crate::services::app_lifecycle::StopHandle;

        let ctx = super::ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        StopHandle::ensure(&ctx).stop().await;
        start_rbac_invalidation_generation_watchdog(&ctx)
            .await
            .expect("shutdown is an idempotent startup skip");
        assert!(!ctx.shared_contains::<RbacInvalidationGenerationWatchdogHandle>());
    }

    #[tokio::test]
    async fn durable_generation_commits_and_rolls_back_with_the_owner_transaction() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let baseline = read_rbac_invalidation_generation(&db).await.unwrap();

        let rolled_back = db.begin().await.unwrap();
        assert_eq!(
            reserve_rbac_invalidation_generation(&rolled_back)
                .await
                .unwrap(),
            baseline + 1
        );
        rolled_back.rollback().await.unwrap();
        assert_eq!(
            read_rbac_invalidation_generation(&db).await.unwrap(),
            baseline
        );

        let committed = db.begin().await.unwrap();
        assert_eq!(
            reserve_rbac_invalidation_generation(&committed)
                .await
                .unwrap(),
            baseline + 1
        );
        committed.commit().await.unwrap();
        assert_eq!(
            read_rbac_invalidation_generation(&db).await.unwrap(),
            baseline + 1
        );
    }

    #[tokio::test]
    async fn watchdog_handle_reports_terminal_tasks() {
        let handle = RbacInvalidationGenerationWatchdogHandle::new(tokio::spawn(async {
            std::future::pending::<()>().await;
        }));
        assert!(handle.is_running());
        handle.abort();
        tokio::task::yield_now().await;
        assert!(!handle.is_running());
    }

    #[tokio::test]
    async fn watchdog_supervisor_restarts_after_panic() {
        let attempts = Arc::new(AtomicUsize::new(0));
        let worker_attempts = attempts.clone();
        let supervisor = tokio::spawn(supervise_rbac_invalidation_generation_watchdog(
            move || {
                let attempt = worker_attempts.fetch_add(1, Ordering::SeqCst);
                async move {
                    if attempt == 0 {
                        panic!("watchdog regression fixture");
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
        .expect("watchdog supervisor should restart the worker");
        supervisor.abort();
    }
}
