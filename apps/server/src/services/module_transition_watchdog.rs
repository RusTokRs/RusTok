use sea_orm::DatabaseConnection;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::task::JoinHandle;
use tracing::{error, info};

use rustok_modules::{
    MAX_STALE_MODULE_OPERATIONS_PER_REAP, ModuleOperationJournal, evaluate_transition_watchdog,
    reap_expired_retention_holds,
};

use crate::services::stop_handle::may_admit_next_worker_operation;

static MODULE_TRANSITION_WATCHDOG_INSTANCE_IDS: AtomicU64 = AtomicU64::new(1);

pub struct ModuleTransitionWatchdogHandle {
    pub instance_id: u64,
    pub join_handle: JoinHandle<()>,
}

impl ModuleTransitionWatchdogHandle {
    pub fn instance_id(&self) -> u64 {
        self.instance_id
    }

    pub fn is_finished(&self) -> bool {
        self.join_handle.is_finished()
    }

    pub fn abort(&self) {
        self.join_handle.abort();
    }

    pub async fn join(self) -> std::result::Result<(), tokio::task::JoinError> {
        self.join_handle.await
    }

    pub(crate) fn into_task(self) -> JoinHandle<()> {
        self.join_handle
    }
}

// Recheck the stop signal between separate durable reconciliation effects.
// Once an effect starts, let it finish before considering the next one.
pub fn spawn_module_transition_watchdog_handle(
    db: DatabaseConnection,
    poll_interval_ms: u64,
    mut stop_rx: tokio::sync::watch::Receiver<bool>,
) -> ModuleTransitionWatchdogHandle {
    let instance_id = MODULE_TRANSITION_WATCHDOG_INSTANCE_IDS.fetch_add(1, Ordering::Relaxed);
    let min_interval_ms = if cfg!(test) { 5 } else { 1_000 };
    let interval = Duration::from_millis(poll_interval_ms.max(min_interval_ms));
    // The security epoch is durable (loaded from the database by each
    // evaluation), so no process-local registry is kept here.

    info!(
        worker = "module_transition_watchdog",
        instance_id, poll_interval_ms, "Starting module transition watchdog background worker"
    );

    let join_handle = tokio::spawn(async move {
        let mut ticker = tokio::time::interval(interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Keep the last committed page across ticks, including no-op pages.
        // A restart begins a new cycle; failed pages are retried in place.
        let mut reaper_cursor = None;
        let mut checkpoint_cursor = None;
        let mut retention_cursor = None;

        loop {
            if !may_admit_next_worker_operation(&stop_rx) {
                break;
            }
            tokio::select! {
                biased;
                changed = stop_rx.changed() => {
                    if changed.is_err() || !may_admit_next_worker_operation(&stop_rx) {
                        info!(
                            worker = "module_transition_watchdog",
                            instance_id,
                            "Module transition watchdog stopping"
                        );
                        break;
                    }
                }
                _ = ticker.tick() => {
                    if !may_admit_next_worker_operation(&stop_rx) {
                        info!(
                            worker = "module_transition_watchdog",
                            instance_id,
                            "Module transition watchdog received shutdown signal"
                        );
                        break;
                    }

                    tracing::debug!(
                        worker = "module_transition_watchdog",
                        instance_id,
                        "Evaluating module lifecycle watchdogs"
                    );

                    match ModuleOperationJournal::reap_stale_page(
                        &db,
                        MAX_STALE_MODULE_OPERATIONS_PER_REAP,
                        reaper_cursor.as_ref(),
                    )
                    .await
                    {
                        Ok((report, next_cursor)) => {
                            reaper_cursor = next_cursor;
                            if report.has_changes() {
                                info!(
                                    worker = "module_transition_watchdog",
                                    instance_id,
                                    scanned = report.scanned,
                                    orphaned = report.orphaned,
                                    committed_hook_unknown = report.committed_hook_unknown,
                                    released_claims = report.released_claims,
                                    "Reconciled stale module lifecycle operations"
                                );
                            }
                        }
                        Err(_err) => {
                            error!(
                                worker = "module_transition_watchdog",
                                instance_id,
                                error_code = "module_operation_reconciliation_failed",
                                "Stale module lifecycle operation reconciliation failed"
                            );
                        }
                    }

                    // The previous stale-operation page may have awaited the
                    // database while shutdown was signaled. Do not admit a new
                    // independent retention-reaping operation after that stop.
                    if !may_admit_next_worker_operation(&stop_rx) {
                        break;
                    }
                    match reap_expired_retention_holds(&db, retention_cursor).await {
                        Ok((report, next_cursor)) => {
                            retention_cursor = next_cursor;
                            if report.has_changes() {
                                info!(
                                    worker = "module_transition_watchdog",
                                    instance_id,
                                    scanned = report.scanned,
                                    expired = report.expired,
                                    deleted = report.deleted,
                                    "Reaped expired module retention holds"
                                );
                            }
                        }
                        Err(_err) => {
                            error!(
                                worker = "module_transition_watchdog",
                                instance_id,
                                error_code = "module_retention_reconciliation_failed",
                                "Expired module retention hold reconciliation failed"
                            );
                        }
                    }

                    // Finish the current reap, but do not start an additional
                    // checkpoint page after host shutdown was requested.
                    if !may_admit_next_worker_operation(&stop_rx) {
                        break;
                    }
                    match evaluate_transition_watchdog(&db, checkpoint_cursor, || {
                        may_admit_next_worker_operation(&stop_rx)
                    })
                    .await
                    {
                        Ok(page) => {
                            // Save scan progress even if none of these rows
                            // changed, or one failed to decode or reconcile.
                            checkpoint_cursor = page.next_cursor;
                            for checkpoint in page.updated {
                                info!(
                                    worker = "module_transition_watchdog",
                                    instance_id,
                                    operation_id = %checkpoint.operation_id,
                                    module_slug = %checkpoint.module_slug,
                                    state = %checkpoint.state.name(),
                                    "Transition watchdog advanced checkpoint state"
                                );
                            }
                            if page.first_failure.is_some() {
                                error!(
                                    worker = "module_transition_watchdog",
                                    instance_id,
                                    scanned = page.scanned,
                                    error_code = "module_transition_watchdog_page_partial_failure",
                                    "Transition watchdog processed a page with checkpoint errors"
                                );
                            }
                        }
                        Err(_err) => {
                            error!(
                                worker = "module_transition_watchdog",
                                instance_id,
                                error_code = "module_transition_watchdog_evaluation_failed",
                                "Transition watchdog evaluation failed"
                            );
                        }
                    }
                }
            }
        }
    });

    ModuleTransitionWatchdogHandle {
        instance_id,
        join_handle,
    }
}

#[cfg(test)]
mod tests {
    use super::spawn_module_transition_watchdog_handle;
    use sea_orm::Database;
    use std::time::Duration;

    #[tokio::test]
    async fn watchdog_handle_instance_id_monotonic() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite");
        let (_stop_tx1, stop_rx1) = tokio::sync::watch::channel(false);
        let (_stop_tx2, stop_rx2) = tokio::sync::watch::channel(false);

        let handle1 = spawn_module_transition_watchdog_handle(db.clone(), 5, stop_rx1);
        let handle2 = spawn_module_transition_watchdog_handle(db, 5, stop_rx2);

        assert!(handle2.instance_id() > handle1.instance_id());

        handle1.abort();
        handle2.abort();
    }

    #[tokio::test]
    async fn watchdog_handle_abort_terminates_task() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite");
        let (_stop_tx, stop_rx) = tokio::sync::watch::channel(false);

        let handle = spawn_module_transition_watchdog_handle(db, 5, stop_rx);
        assert!(!handle.is_finished());

        handle.abort();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(handle.is_finished());
    }

    #[tokio::test]
    async fn watchdog_exits_when_shutdown_channel_is_already_closed() {
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        drop(stop_tx);
        let handle = spawn_module_transition_watchdog_handle(
            sea_orm::DatabaseConnection::default(),
            5,
            stop_rx,
        );
        tokio::time::timeout(Duration::from_secs(1), handle.join())
            .await
            .expect("closed shutdown channel terminates watchdog")
            .expect("watchdog task completed");
    }

    #[tokio::test]
    async fn watchdog_stops_on_shutdown_signal() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite");
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);

        let handle = spawn_module_transition_watchdog_handle(db, 5, stop_rx);
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!handle.is_finished());

        stop_tx.send(true).expect("shutdown signal sent");
        tokio::time::timeout(Duration::from_secs(5), handle.join())
            .await
            .expect("watchdog exits cleanly within timeout")
            .expect("watchdog task completed");
    }
}
