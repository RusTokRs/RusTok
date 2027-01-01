use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rustok_core::{Error, Result};
use rustok_outbox_ports::OutboxPruneReport;
#[cfg(feature = "outbox-worker")]
use rustok_outbox_ports::{OutboxRetentionConfig, SharedOutboxRetentionPort};
use rustok_outbox_storage::idempotency;
use sea_orm::DatabaseConnection;
use tokio::task::JoinHandle;

use rustok_runtime::may_admit_next_worker_operation;

#[cfg(feature = "outbox-worker")]
static OUTBOX_RETENTION_FAILURE_TOTAL: AtomicU64 = AtomicU64::new(0);
static OWNER_RECEIPT_RETENTION_FAILURE_TOTAL: AtomicU64 = AtomicU64::new(0);
const OUTBOX_RETENTION_FAILURE_RETRY_DELAY: Duration = Duration::from_secs(60);

#[derive(Clone, Copy)]
enum PruneCycle {
    Complete,
    BatchExhausted,
    Failed,
}

fn next_prune_delay(interval: Duration, cycle: PruneCycle) -> Duration {
    match cycle {
        PruneCycle::Complete => interval,
        PruneCycle::BatchExhausted => Duration::from_millis(50).min(interval),
        PruneCycle::Failed => OUTBOX_RETENTION_FAILURE_RETRY_DELAY.min(interval),
    }
}

/// Failure counter of the retention supervisor.
///
/// A prune failure is not fatal: an unsuccessful sweep retries after at most
/// one minute, while successful sweeps follow the configured interval and
/// unfinished batches continue promptly. Operators alert on the counter
/// instead of on a silent no-op pruner.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OutboxRetentionSupervisorMetricsSnapshot {
    pub failure_total: u64,
}

#[cfg(feature = "outbox-worker")]
pub fn outbox_retention_supervisor_metrics_snapshot() -> OutboxRetentionSupervisorMetricsSnapshot {
    OutboxRetentionSupervisorMetricsSnapshot {
        failure_total: OUTBOX_RETENTION_FAILURE_TOTAL.load(Ordering::Relaxed),
    }
}

pub fn owner_receipt_retention_failure_total() -> u64 {
    OWNER_RECEIPT_RETENTION_FAILURE_TOTAL.load(Ordering::Relaxed)
}

/// Runtime shape of the retention worker: how often to prune and the bounded
/// window/batch the owner applies.
#[cfg(feature = "outbox-worker")]
#[derive(Clone)]
pub struct OutboxRetentionRuntimeConfig {
    pub interval: Duration,
    pub retention: SharedOutboxRetentionPort,
    pub policy: OutboxRetentionConfig,
}

/// Receipt maintenance on deployments where there is no Outbox relay.
#[derive(Clone)]
pub struct OwnerReceiptRetentionRuntimeConfig {
    pub db: DatabaseConnection,
    pub interval: Duration,
    pub window: Option<chrono::Duration>,
    pub batch_size: u64,
}

enum RetentionTarget {
    #[cfg(feature = "outbox-worker")]
    Outbox(OutboxRetentionRuntimeConfig),
    OwnerReceipts(OwnerReceiptRetentionRuntimeConfig),
}

impl RetentionTarget {
    async fn prune_once(&self) -> Result<OutboxPruneReport> {
        let config = match self {
            #[cfg(feature = "outbox-worker")]
            Self::Outbox(config) => {
                config
                    .policy
                    .validate()
                    .map_err(|error| Error::Validation(error.to_string()))?;
                let context = retention_worker_context();
                let projection = config
                    .retention
                    .prune_once(context, config.policy)
                    .await
                    .map_err(|error| Error::External(error.to_string()))?;
                projection
                    .validate(&config.policy)
                    .map_err(|error| Error::External(error.to_string()))?;
                return Ok(projection.report);
            }
            Self::OwnerReceipts(config) => config,
        };
        let pruned_receipts = match config.window {
            Some(window) => {
                idempotency::prune_terminal_receipts(&config.db, window, config.batch_size)
                    .await
                    .map_err(|error| Error::External(error.to_string()))?
            }
            None => {
                idempotency::verify_receipt_retention_policy(&config.db, None)
                    .await
                    .map_err(|error| Error::External(error.to_string()))?;
                0
            }
        };
        Ok(OutboxPruneReport {
            pruned_receipts,
            batch_exhausted: pruned_receipts >= config.batch_size,
            ..Default::default()
        })
    }
}

#[cfg(feature = "outbox-worker")]
fn retention_worker_context() -> rustok_api::PortContext {
    rustok_api::PortContext::new(
        "platform",
        rustok_api::PortActor::service("rustok-server.outbox-retention-worker"),
        "und",
        format!("outbox-retention:{}", uuid::Uuid::new_v4()),
    )
    .with_idempotency_key(format!("outbox-retention-tick:{}", uuid::Uuid::new_v4()))
    .with_deadline(Duration::from_secs(600))
}

#[cfg(feature = "outbox-worker")]
pub fn spawn_outbox_retention_worker(
    config: OutboxRetentionRuntimeConfig,
    stop_rx: tokio::sync::watch::Receiver<bool>,
) -> JoinHandle<()> {
    spawn_retention_worker(
        config.interval,
        RetentionTarget::Outbox(config),
        "outbox_retention",
        &OUTBOX_RETENTION_FAILURE_TOTAL,
        stop_rx,
    )
}

pub fn spawn_owner_receipt_retention_worker(
    config: OwnerReceiptRetentionRuntimeConfig,
    stop_rx: tokio::sync::watch::Receiver<bool>,
) -> JoinHandle<()> {
    spawn_retention_worker(
        config.interval,
        RetentionTarget::OwnerReceipts(config),
        "owner_receipt_retention",
        &OWNER_RECEIPT_RETENTION_FAILURE_TOTAL,
        stop_rx,
    )
}

fn spawn_retention_worker(
    interval: Duration,
    target: RetentionTarget,
    worker: &'static str,
    failures: &'static AtomicU64,
    stop_rx: tokio::sync::watch::Receiver<bool>,
) -> JoinHandle<()> {
    if interval.is_zero() {
        tracing::error!(
            worker,
            error_code = "outbox_retention_interval_invalid",
            "Retention worker requires a non-zero polling interval"
        );
        return tokio::spawn(async {});
    }
    tracing::debug!(
        worker,
        interval_ms = interval.as_millis(),
        "Spawning retention worker"
    );
    tokio::spawn(supervise_retention(
        interval, target, worker, failures, stop_rx,
    ))
}

async fn supervise_retention(
    interval: Duration,
    target: RetentionTarget,
    worker: &'static str,
    failures: &'static AtomicU64,
    mut stop_rx: tokio::sync::watch::Receiver<bool>,
) {
    loop {
        if !may_admit_next_worker_operation(&stop_rx) {
            tracing::info!(worker, "Retention worker received shutdown signal, exiting");
            return;
        }

        let cycle = match target.prune_once().await {
            Ok(report) => {
                if report.pruned > 0
                    || report.pruned_failed > 0
                    || report.pruned_receipts > 0
                    || report.batch_exhausted
                {
                    tracing::info!(
                        worker,
                        pruned_events = report.pruned,
                        pruned_failed_events = report.pruned_failed,
                        pruned_receipts = report.pruned_receipts,
                        batch_exhausted = report.batch_exhausted,
                        "Retention prune run completed"
                    );
                } else {
                    tracing::debug!(worker, "Retention prune run found nothing to prune");
                }
                if report.batch_exhausted {
                    PruneCycle::BatchExhausted
                } else {
                    PruneCycle::Complete
                }
            }
            Err(error) => {
                failures.fetch_add(1, Ordering::Relaxed);
                tracing::error!(
                    worker,
                    error_code = "outbox_retention_prune_failed",
                    error = %error,
                    "Retention prune failed"
                );
                PruneCycle::Failed
            }
        };

        let delay = next_prune_delay(interval, cycle);

        tokio::select! {
            _ = tokio::time::sleep(delay) => {}
            changed = stop_rx.changed() => {
                if changed.is_err() || *stop_rx.borrow() {
                    tracing::info!(worker, "Retention worker received shutdown signal, exiting");
                    return;
                }
            }
        }
    }
}

#[cfg(all(test, feature = "outbox-worker"))]
mod tests {
    use super::{
        OutboxRetentionRuntimeConfig, outbox_retention_supervisor_metrics_snapshot,
        spawn_outbox_retention_worker,
    };
    use rustok_outbox::{OutboxRetention, OutboxRetentionConfig};
    use sea_orm::{ConnectionTrait, Database};
    use sea_orm_migration::prelude::{MigrationTrait, SchemaManager};
    use std::{sync::Arc, time::Duration};

    async fn test_db() -> sea_orm::DatabaseConnection {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite");
        rustok_outbox::SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .expect("sys_events schema");
        db
    }

    struct SelectedRetention {
        calls: std::sync::atomic::AtomicU64,
        expected: OutboxRetentionConfig,
    }

    #[async_trait::async_trait]
    impl rustok_outbox_ports::OutboxRetentionPort for SelectedRetention {
        async fn prune_once(
            &self,
            context: rustok_api::PortContext,
            policy: OutboxRetentionConfig,
        ) -> std::result::Result<
            rustok_outbox_ports::OutboxRetentionProjection,
            rustok_api::PortError,
        > {
            rustok_outbox_ports::require_outbox_retention_policy(&context)?;
            assert_eq!(policy, self.expected);
            let first = self
                .calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                == 0;
            Ok(rustok_outbox_ports::OutboxRetentionProjection {
                policy: if first {
                    OutboxRetentionConfig {
                        batch_size: policy.batch_size + 1,
                        ..policy
                    }
                } else {
                    policy
                },
                report: rustok_outbox_ports::OutboxPruneReport::default(),
            })
        }
    }

    #[tokio::test]
    async fn selected_retention_rejects_foreign_policy_projection_without_fallback() {
        let policy = OutboxRetentionConfig::default();
        let selected = Arc::new(SelectedRetention {
            calls: std::sync::atomic::AtomicU64::new(0),
            expected: policy,
        });
        let target = super::RetentionTarget::Outbox(OutboxRetentionRuntimeConfig {
            interval: Duration::from_secs(1),
            retention: selected.clone(),
            policy,
        });
        assert!(
            target
                .prune_once()
                .await
                .unwrap_err()
                .to_string()
                .contains("retention_policy_mismatch")
        );
        assert_eq!(selected.calls.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(
            target.prune_once().await.unwrap(),
            rustok_outbox_ports::OutboxPruneReport::default()
        );
        assert_eq!(selected.calls.load(std::sync::atomic::Ordering::Relaxed), 2);
    }

    #[tokio::test]
    async fn supervisor_stops_on_the_shutdown_signal() {
        let db = test_db().await;
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let handle = spawn_outbox_retention_worker(
            OutboxRetentionRuntimeConfig {
                interval: Duration::from_millis(5),
                policy: OutboxRetentionConfig {
                    batch_size: 10,
                    ..Default::default()
                },
                retention: Arc::new(OutboxRetention::new(db).with_config(OutboxRetentionConfig {
                    batch_size: 10,
                    ..Default::default()
                })),
            },
            stop_rx,
        );

        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!handle.is_finished());

        stop_tx.send(true).expect("shutdown signal");
        tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("supervisor exits")
            .expect("supervisor task joins");
    }

    #[tokio::test]
    async fn supervisor_counts_a_failed_prune_run() {
        let db = test_db().await;
        db.execute_unprepared("DROP TABLE sys_events")
            .await
            .expect("drop table to force a prune failure");
        let failures_before = outbox_retention_supervisor_metrics_snapshot().failure_total;
        let (_stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let handle = spawn_outbox_retention_worker(
            OutboxRetentionRuntimeConfig {
                interval: Duration::from_millis(5),
                retention: Arc::new(OutboxRetention::new(db)),
                policy: OutboxRetentionConfig::default(),
            },
            stop_rx,
        );

        for _ in 0..200 {
            if outbox_retention_supervisor_metrics_snapshot().failure_total > failures_before {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(
            outbox_retention_supervisor_metrics_snapshot().failure_total > failures_before,
            "a failed prune run must be observable"
        );
        handle.abort();
    }

    #[test]
    fn failure_uses_bounded_retry_without_changing_success_or_batch_cadence() {
        let daily = Duration::from_secs(86_400);
        assert_eq!(
            super::next_prune_delay(daily, super::PruneCycle::Complete),
            daily
        );
        assert_eq!(
            super::next_prune_delay(daily, super::PruneCycle::Failed),
            Duration::from_secs(60),
        );
        assert_eq!(
            super::next_prune_delay(daily, super::PruneCycle::BatchExhausted),
            Duration::from_millis(50),
        );
        let short_interval = Duration::from_secs(10);
        assert_eq!(
            super::next_prune_delay(short_interval, super::PruneCycle::Failed),
            short_interval,
        );
    }

    #[test]
    fn metrics_snapshot_defaults_and_equality() {
        let snapshot1 = super::OutboxRetentionSupervisorMetricsSnapshot::default();
        let snapshot2 = super::OutboxRetentionSupervisorMetricsSnapshot { failure_total: 0 };
        assert_eq!(snapshot1, snapshot2);
        assert_eq!(snapshot1.failure_total, 0);
    }

    #[tokio::test]
    async fn zero_interval_fails_closed_instead_of_busy_looping() {
        let database = test_db().await;
        let retention = OutboxRetention::new(database);
        let (_stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let handle = spawn_outbox_retention_worker(
            OutboxRetentionRuntimeConfig {
                interval: Duration::ZERO,
                retention: Arc::new(retention),
                policy: OutboxRetentionConfig::default(),
            },
            stop_rx,
        );

        tokio::time::timeout(Duration::from_secs(1), handle)
            .await
            .expect("zero-interval retention worker must exit immediately")
            .expect("worker task should exit cleanly");
    }
}

#[cfg(test)]
mod receipt_tests {
    use super::*;
    use sea_orm::Database;
    use sea_orm_migration::SchemaManager;

    #[tokio::test]
    async fn receipt_retention_works_without_the_event_queue_schema() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let schema = SchemaManager::new(&db);
        rustok_outbox_storage::migration::prepare_owner_operation_receipt_schema(&schema)
            .await
            .unwrap();
        assert!(!schema.has_table("sys_events").await.unwrap());
        let target = RetentionTarget::OwnerReceipts(OwnerReceiptRetentionRuntimeConfig {
            db: db.clone(),
            interval: Duration::from_secs(60),
            window: Some(chrono::Duration::days(90)),
            batch_size: 10,
        });
        let report = target.prune_once().await.unwrap();
        assert_eq!(report.pruned_receipts, 0);
        assert!(!report.batch_exhausted);
        assert!(!schema.has_table("sys_events").await.unwrap());
        // The shared receipt policy remains authoritative after a sweep.
        assert!(
            idempotency::verify_receipt_retention_policy(&db, None)
                .await
                .is_err()
        );
    }
}
