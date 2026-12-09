//! Supervision of the Events Outbox delivery route.
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures_util::FutureExt;
use rustok_api::{PortActor, PortContext};
use rustok_core::events::EventTransport;
use sea_orm::DatabaseConnection;
use rustok_outbox::{OutboxRelay, OutboxRelayPort, OutboxRelayRunOnceRequest};
pub use rustok_outbox::{RelayConfig, RelayMetricsSnapshot};
use rustok_runtime::{may_admit_next_worker_operation, wait_for_worker_retry_or_stop};
use tokio::task::JoinHandle;

static OUTBOX_RELAY_SUPERVISOR_RESTART_TOTAL: AtomicU64 = AtomicU64::new(0);

#[derive(Clone)]
pub struct RelayRuntimeConfig {
    pub interval: Duration,
    pub relay: OutboxRelay,
}

impl RelayRuntimeConfig {
    pub fn new(interval: Duration, relay: OutboxRelay, policy: RelayConfig) -> Self {
        Self {
            interval,
            relay: relay.with_config(policy),
        }
    }

    pub async fn verify_startup_route(&self) -> rustok_core::Result<()> {
        self.relay.verify_startup_route().await
    }

    pub fn metrics(&self) -> RelayMetricsSnapshot {
        self.relay.metrics()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OutboxRelaySupervisorMetricsSnapshot {
    pub restart_total: u64,
}

pub fn outbox_relay_supervisor_metrics_snapshot() -> OutboxRelaySupervisorMetricsSnapshot {
    OutboxRelaySupervisorMetricsSnapshot {
        restart_total: OUTBOX_RELAY_SUPERVISOR_RESTART_TOTAL.load(Ordering::Relaxed),
    }
}

/// Admit local delivery without abandoning durable legacy route obligations.
/// This check is available even when no Iggy client is linked.
pub async fn verify_local_outbox_resume(
    db: &impl sea_orm::ConnectionTrait,
) -> rustok_core::Result<()> {
    rustok_outbox_storage::OutboxConsumer::verify_local_resume(db).await
}

/// Preserve the established local delivery identity across restarts.
pub fn local_outbox_relay(
    db: &DatabaseConnection,
    target: Arc<dyn EventTransport>,
) -> OutboxRelay {
    OutboxRelay::new(db.clone(), target).with_delivery_route("server-local")
}

pub fn spawn_outbox_relay_worker(
    config: RelayRuntimeConfig,
    stop_rx: tokio::sync::watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(supervise_outbox_relay(
        stop_rx,
        config.interval,
        move || {
            let relay = config.relay.clone();
            async move {
                if let Err(error) = OutboxRelayPort::process_pending_once(
                    &relay,
                    outbox_relay_worker_context(),
                    OutboxRelayRunOnceRequest {
                        max_batch_hint: None,
                    },
                )
                .await
                {
                    tracing::error!(
                        kind = ?error.kind,
                        code = %error.code,
                        retryable = error.retryable,
                        "Relay processing error"
                    );
                }
            }
        },
    ))
}

/// Own each admitted pass in the supervisor task itself. Graceful shutdown
/// never races the pass against the stop watch; forced abort drops the pass
/// with its owner rather than detaching a second task.
async fn supervise_outbox_relay<F, Fut>(
    mut stop_rx: tokio::sync::watch::Receiver<bool>,
    interval: Duration,
    mut process: F,
) where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut previous_panic = None;
    loop {
        if !may_admit_next_worker_operation(&stop_rx) {
            if let Some(panic) = previous_panic {
                tracing::error!(
                    failure_code = "outbox_relay_shutdown_join_failed",
                    "Outbox relay pass panicked before shutdown completed"
                );
                // Propagate the original unwind, not a new panic.
                std::panic::resume_unwind(panic);
            }
            return;
        }

        // Only a newly admitted pass supersedes a prior failed pass.
        drop(previous_panic.take());
        tracing::debug!(worker = "outbox_relay", "Outbox relay pass starting");
        // Construct and poll the pass inside the unwind boundary.
        let outcome = std::panic::AssertUnwindSafe(async { process().await })
            .catch_unwind()
            .await;
        match outcome {
            Ok(()) => {
                if wait_for_worker_retry_or_stop(
                    OutboxRelay::next_poll_delay(interval),
                    &mut stop_rx,
                )
                .await
                {
                    return;
                }
            }
            Err(panic) => {
                previous_panic = Some(panic);
                if may_admit_next_worker_operation(&stop_rx) {
                    OUTBOX_RELAY_SUPERVISOR_RESTART_TOTAL.fetch_add(1, Ordering::Relaxed);
                    tracing::error!(
                        failure_code = "outbox_relay_worker_panicked",
                        "Outbox relay pass panicked; restarting in 5s"
                    );
                    if wait_for_worker_retry_or_stop(Duration::from_secs(5), &mut stop_rx).await {
                        // The next loop check propagates the retained unwind.
                        continue;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod outbox_relay_shutdown_tests {
    use super::*;
    use rustok_core::events::{EventEnvelope, EventTransport, ReliabilityLevel};
    use rustok_outbox::RelayConfig;
    use std::{any::Any, sync::Arc};
    use sea_orm::{Database, EntityTrait, Set};
    use sea_orm_migration::{MigrationTrait, SchemaManager};
    use std::sync::Mutex;
    use tokio::sync::oneshot;
    use uuid::Uuid;

    struct BlockingDelivery {
        started: Mutex<Option<oneshot::Sender<()>>>,
        complete: Mutex<Option<oneshot::Receiver<()>>>,
    }

    #[async_trait::async_trait]
    impl EventTransport for BlockingDelivery {
        async fn publish(&self, _envelope: EventEnvelope) -> rustok_core::Result<()> {
            let started = self.started.lock().expect("started lock").take();
            if let Some(started) = started {
                started.send(()).expect("notify dispatch start");
            }
            let complete = self
                .complete
                .lock()
                .expect("complete lock")
                .take()
                .expect("one dispatched event");
            complete.await.expect("permit external delivery completion");
            Ok(())
        }

        fn reliability_level(&self) -> ReliabilityLevel {
            ReliabilityLevel::InMemory
        }

        fn as_any(&self) -> &dyn Any {
            self
        }
    }

    #[tokio::test]
    async fn closed_stop_watch_rejects_relay_pass_before_first_poll() {
        let (stop, stop_rx) = tokio::sync::watch::channel(false);
        drop(stop);
        let worker = tokio::spawn(supervise_outbox_relay(
            stop_rx,
            Duration::from_millis(5),
            || async { panic!("closed stop watch admitted a pass") },
        ));
        tokio::time::timeout(Duration::from_secs(1), worker)
            .await
            .expect("closed watch stops worker")
            .expect("no pass was admitted");
    }

    #[tokio::test]
    async fn relay_pass_panic_during_stop_is_visible_to_joiner() {
        let (stop, stop_rx) = tokio::sync::watch::channel(false);
        let (started_tx, started_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel::<()>();
        let mut pass = Some((started_tx, release_rx));
        let worker = tokio::spawn(supervise_outbox_relay(
            stop_rx,
            Duration::from_millis(5),
            move || {
                let (started, release) = pass.take().expect("only one pass");
                async move {
                    started.send(()).expect("pass started");
                    release.await.expect("release admitted pass");
                    panic!("simulated pass failure");
                }
            },
        ));
        started_rx.await.expect("pass admitted");
        stop.send(true).expect("shutdown signal");
        release_tx.send(()).expect("pass remains owned during stop");
        let error = tokio::time::timeout(Duration::from_secs(1), worker)
            .await
            .expect("worker exits")
            .expect_err("panicked pass must not report graceful completion");
        assert!(error.is_panic());
    }

    #[tokio::test]
    async fn graceful_stop_finishes_outbox_publication_and_acknowledgement() {
        use rustok_outbox::{SysEventsMigration, entity};
        let db = Database::connect("sqlite::memory:").await.expect("sqlite");
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .expect("outbox schema");

        let tenant_id = Uuid::new_v4();
        let event = EventEnvelope::new(
            tenant_id,
            None,
            rustok_core::events::DomainEvent::TenantUpdated { tenant_id },
        );
        entity::Entity::insert(entity::ActiveModel {
            id: Set(event.id),
            tenant_id: Set(Some(tenant_id)),
            event_type: Set(event.event_type.clone()),
            schema_version: Set(i16::try_from(event.schema_version).expect("schema version fits")),
            payload: Set(serde_json::to_value(&event).expect("serialize event")),
            status: Set(entity::SysEventStatus::Pending),
            retry_count: Set(0),
            next_attempt_at: Set(None),
            last_error: Set(None),
            claimed_by: Set(None),
            claimed_at: Set(None),
            created_at: Set(chrono::Utc::now()),
            dispatched_at: Set(None),
        })
        .exec_without_returning(&db)
        .await
        .expect("queue one event");

        let (started_tx, started_rx) = oneshot::channel();
        let (complete_tx, complete_rx) = oneshot::channel();
        let transport = Arc::new(BlockingDelivery {
            started: Mutex::new(Some(started_tx)),
            complete: Mutex::new(Some(complete_rx)),
        });
        let relay = local_outbox_relay(&db, transport).with_config(RelayConfig {
            worker_id: "graceful-outbox-relay".to_string(),
            ..RelayConfig::default()
        });
        let (stop, stop_rx) = tokio::sync::watch::channel(false);
        let supervisor = spawn_outbox_relay_worker(
            RelayRuntimeConfig {
                interval: Duration::from_millis(5),
                relay,
            },
            stop_rx,
        );

        tokio::time::timeout(Duration::from_secs(2), started_rx)
            .await
            .expect("outbox dispatch began")
            .expect("publication started");
        stop.send(true).expect("shutdown signal");
        assert!(
            !supervisor.is_finished(),
            "stop must not cancel the current publish before acknowledgement"
        );
        complete_tx.send(()).expect("permit publish completion");
        tokio::time::timeout(Duration::from_secs(2), supervisor)
            .await
            .expect("cooperative relay drain")
            .expect("relay supervisor joined");

        let acknowledged = entity::Entity::find_by_id(event.id)
            .one(&db)
            .await
            .expect("read outbox event")
            .expect("queued event retained");
        assert_eq!(acknowledged.status, entity::SysEventStatus::Dispatched);
    }
}

fn outbox_relay_worker_context() -> PortContext {
    PortContext::new(
        "platform",
        PortActor::service("rustok-server.outbox-relay-worker"),
        "und",
        format!("outbox-relay-worker:{}", uuid::Uuid::new_v4()),
    )
    .with_idempotency_key(format!("outbox-relay-tick:{}", uuid::Uuid::new_v4()))
    // One relay pass may dispatch a full batch; the deadline bounds the
    // whole pass, not a single event, so it must cover batch latency.
    .with_deadline(Duration::from_secs(600))
}
