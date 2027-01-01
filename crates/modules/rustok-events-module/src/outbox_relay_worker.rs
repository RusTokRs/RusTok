//! Supervision of the Events Outbox delivery route.
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures_util::FutureExt;
use rustok_api::{PortActor, PortContext};
pub use rustok_outbox_ports::RelayMetricsSnapshot;
use rustok_outbox_ports::{
    OutboxRelayPort, OutboxRelayRunOnceRequest, SharedOutboxRelayRuntimePort, relay_poll_delay,
};
use rustok_runtime::{may_admit_next_worker_operation, wait_for_worker_retry_or_stop};
use tokio::task::JoinHandle;

static OUTBOX_RELAY_SUPERVISOR_RESTART_TOTAL: AtomicU64 = AtomicU64::new(0);

#[derive(Clone)]
pub struct RelayRuntimeConfig {
    pub interval: Duration,
    pub relay: SharedOutboxRelayRuntimePort,
}

impl RelayRuntimeConfig {
    pub fn new(interval: Duration, relay: SharedOutboxRelayRuntimePort) -> Self {
        Self { interval, relay }
    }

    pub async fn verify_startup_route(&self) -> Result<(), rustok_api::PortError> {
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
                let request = OutboxRelayRunOnceRequest {
                    max_batch_hint: None,
                };
                if let Err(error) = OutboxRelayPort::process_pending_once(
                    relay.as_ref(),
                    outbox_relay_worker_context(),
                    request.clone(),
                )
                .await
                .and_then(|report| report.validate(&request))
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
                if wait_for_worker_retry_or_stop(relay_poll_delay(interval), &mut stop_rx).await {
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
    use sea_orm::{Database, EntityTrait, Set};
    use sea_orm_migration::{MigrationTrait, SchemaManager};
    use std::sync::Mutex;
    use std::{any::Any, sync::Arc};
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

    struct SelectedRelay {
        stop: tokio::sync::watch::Sender<bool>,
        calls: AtomicU64,
        preflight: AtomicU64,
    }

    #[async_trait::async_trait]
    impl OutboxRelayPort for SelectedRelay {
        async fn process_pending_once(
            &self,
            context: PortContext,
            request: OutboxRelayRunOnceRequest,
        ) -> Result<rustok_outbox_ports::OutboxRelayRunOnceProjection, rustok_api::PortError>
        {
            rustok_outbox_ports::require_outbox_relay_policy(&context)?;
            assert_eq!(request.max_batch_hint, None);
            assert_eq!(self.preflight.load(Ordering::Relaxed), 1);
            self.calls.fetch_add(1, Ordering::Relaxed);
            self.stop.send(true).expect("worker stop receiver");
            Ok(rustok_outbox_ports::OutboxRelayRunOnceProjection {
                claimed_count: 1,
                success_total: 1,
                failure_total: 0,
                retry_total: 0,
                dlq_total: 0,
                processed_total: 1,
            })
        }
    }
    #[async_trait::async_trait]
    impl rustok_outbox_ports::OutboxRelayRuntimePort for SelectedRelay {
        async fn verify_startup_route(&self) -> Result<(), rustok_api::PortError> {
            self.preflight.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
        fn metrics(&self) -> RelayMetricsSnapshot {
            RelayMetricsSnapshot {
                processed_total: self.calls.load(Ordering::Relaxed),
                ..Default::default()
            }
        }
    }

    #[tokio::test]
    async fn worker_preflight_dispatch_and_metrics_use_the_same_selected_runtime() {
        let (stop, stop_rx) = tokio::sync::watch::channel(false);
        let selected = Arc::new(SelectedRelay {
            stop,
            calls: AtomicU64::new(0),
            preflight: AtomicU64::new(0),
        });
        let config = RelayRuntimeConfig::new(Duration::from_millis(5), selected.clone());
        config
            .verify_startup_route()
            .await
            .expect("selected preflight");
        assert_eq!(config.metrics().processed_total, 0);
        let worker = spawn_outbox_relay_worker(config.clone(), stop_rx);
        tokio::time::timeout(Duration::from_secs(2), worker)
            .await
            .expect("selected pass finishes")
            .expect("worker joins");
        assert_eq!(config.metrics().processed_total, 1);
        assert_eq!(selected.calls.load(Ordering::Relaxed), 1);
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
        let policy = RelayConfig {
            worker_id: "graceful-outbox-relay".to_string(),
            ..RelayConfig::default()
        };
        let relay = rustok_outbox_ports::OutboxRuntimeFactory::local_relay(
            &rustok_outbox::NativeOutboxRuntimeFactory,
            &db,
            transport,
            &policy,
        )
        .unwrap()
        .into_selected(&policy)
        .unwrap();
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
