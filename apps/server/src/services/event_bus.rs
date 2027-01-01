use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::FutureExt;
use rustok_core::events::{
    BackpressureConfig, BackpressureController, BackpressureOwnership, EventEnvelope,
    EventTransport, PrimaryEventReceiver, TransactionalEventBus,
};
use rustok_core::{EventBus, EventConsumerRuntime};
use tokio::sync::{broadcast, watch};
use tokio::task::JoinHandle;

use crate::common::settings::RustokSettings;
use crate::services::app_lifecycle::{
    RuntimeShutdownFailures, StopHandle, record_runtime_shutdown_failure,
};
use crate::services::event_transport_factory::EventRuntime;
use crate::services::server_runtime_context::ServerRuntimeContext;
use crate::services::stop_handle::{
    may_admit_next_worker_operation, wait_for_worker_retry_or_stop,
};

const EVENT_FORWARDER_RESTART_DELAY: Duration = Duration::from_secs(1);
const EVENT_FORWARDER_INITIAL_RETRY_DELAY: Duration = Duration::from_millis(100);
const EVENT_FORWARDER_MAX_RETRY_DELAY: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct SharedEventBus(pub Arc<EventBus>);

#[derive(Clone, Default)]
struct EventBusStartLock(Arc<Mutex<()>>);

struct AbortOnDropEventForwarderTask {
    task: Mutex<Option<JoinHandle<()>>>,
}

impl AbortOnDropEventForwarderTask {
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

impl Drop for AbortOnDropEventForwarderTask {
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

#[derive(Clone)]
pub struct EventForwarderHandle {
    task: Arc<AbortOnDropEventForwarderTask>,
    stop_tx: watch::Sender<bool>,
}

impl EventForwarderHandle {
    #[cfg(test)]
    pub(crate) fn for_shutdown_test() -> (Self, Vec<tokio::task::AbortHandle>) {
        let (stop_tx, mut stop_rx) = watch::channel(false);
        let task = tokio::spawn(async move {
            drop(stop_rx.changed().await);
        });
        let tasks = vec![task.abort_handle()];
        (Self::new(task, stop_tx), tasks)
    }

    fn new(task: JoinHandle<()>, stop_tx: watch::Sender<bool>) -> Self {
        Self {
            task: Arc::new(AbortOnDropEventForwarderTask::new(task)),
            stop_tx,
        }
    }

    pub fn is_running(&self) -> bool {
        self.task.is_running()
    }

    pub(crate) fn abort(&self) {
        self.task.abort();
    }

    pub(crate) fn request_stop(&self) {
        self.stop_tx.send_replace(true);
    }

    pub(crate) fn take_task(&self) -> Option<JoinHandle<()>> {
        self.task.take_task()
    }
}

pub fn event_bus_from_context(ctx: &ServerRuntimeContext) -> EventBus {
    tracing::debug!("Resolving EventBus from ServerRuntimeContext");
    let start_lock = ctx.shared_get_or_insert_with(EventBusStartLock::default);
    let _start_guard = start_lock
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    let bus = if let Some(shared) = ctx.shared_get::<SharedEventBus>() {
        Arc::clone(&shared.0)
    } else {
        let bus = Arc::new(build_event_bus(ctx, Some(ctx.settings())));
        ctx.shared_insert(SharedEventBus(Arc::clone(&bus)));
        bus
    };

    ensure_event_forwarder(ctx, Arc::clone(&bus));
    (*bus).clone()
}

/// A full host publishes its delivery graph. A registry-only host publishes
/// just the writer selected by Events.
fn shared_event_transport(ctx: &ServerRuntimeContext) -> Option<Arc<dyn EventTransport>> {
    ctx.shared_get::<Arc<EventRuntime>>()
        .map(|runtime| Arc::clone(&runtime.transport))
        .or_else(|| ctx.shared_get::<Arc<dyn EventTransport>>())
}

/// A durable owner must use the admitted Events graph, not a standalone
/// transport registered for an unrelated caller or a pre-composition fixture.
/// Reliability alone does not establish owner-transaction admission.
pub(crate) fn durable_transactional_writer_available(ctx: &ServerRuntimeContext) -> bool {
    use rustok_core::events::ReliabilityLevel;
    ctx.shared_get::<Arc<EventRuntime>>()
        .is_some_and(|runtime| {
            runtime.transport.supports_transactional_writes()
                && matches!(
                    runtime.transport.reliability_level(),
                    ReliabilityLevel::Outbox | ReliabilityLevel::Streaming
                )
        })
}

fn ensure_event_forwarder(ctx: &ServerRuntimeContext, bus: Arc<EventBus>) {
    let Some(transport) = shared_event_transport(ctx) else {
        return;
    };

    let stop = StopHandle::ensure(ctx);
    if stop.is_stopping() {
        return;
    }

    if let Some(existing) = ctx.shared_get::<EventForwarderHandle>() {
        if existing.is_running() {
            return;
        }
        tracing::warn!("Event forwarder stopped; replacing supervised runtime");
        // A terminated owner cannot prove that its accepted queue persisted.
        record_runtime_shutdown_failure(ctx, "Event forwarder terminated before drain");
        existing.abort();
    }

    // The forwarder has a dedicated drain signal. The global StopHandle first
    // quiesces producers; shutdown requests this signal only after they have
    // joined, so a final in-flight publication cannot race an empty-queue exit.
    let (forwarder_stop_tx, forwarder_stop_rx) = watch::channel(false);
    // Subscribe before returning the bus to publishers. Spawning a task and
    // subscribing inside it leaves a startup window where broadcast::send
    // reports no receivers and the first accepted domain event is rejected.
    let initial_receiver = match bus.subscribe_primary() {
        Ok(receiver) => {
            EventForwarderReceiver::new_primary(receiver, RuntimeShutdownFailures::ensure(ctx))
        }
        Err(error) => {
            tracing::error!(%error, "Cannot install primary event forwarder");
            record_runtime_shutdown_failure(ctx, "Event forwarder primary admission failed");
            return;
        }
    };
    let task = tokio::spawn(supervise_event_forwarder(
        bus,
        transport,
        forwarder_stop_rx,
        initial_receiver,
    ));
    ctx.shared_insert(EventForwarderHandle::new(task, forwarder_stop_tx));
}

pub(crate) fn take_forwarder_task_for_shutdown(
    ctx: &ServerRuntimeContext,
) -> Option<JoinHandle<()>> {
    let start_lock = ctx.shared_get_or_insert_with(EventBusStartLock::default);
    let _start_guard = start_lock
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ctx.shared_take::<EventForwarderHandle>()
        .and_then(|forwarder| {
            forwarder.request_stop();
            forwarder.take_task()
        })
}

async fn supervise_event_forwarder(
    _bus: Arc<EventBus>,
    transport: Arc<dyn EventTransport>,
    mut stop_rx: watch::Receiver<bool>,
    mut receiver: EventForwarderReceiver,
) {
    // Retain the same receiver and its primary slot ownership across retries.
    loop {
        let outcome = AssertUnwindSafe(run_event_forwarder_with_receiver(
            &mut receiver,
            Arc::clone(&transport),
            stop_rx.clone(),
        ))
        .catch_unwind()
        .await;

        if outcome.is_err() {
            // Unlike transport.publish panics (retried with the same envelope),
            // an unwind outside that boundary may have consumed an event.
            receiver
                .failures
                .record("Event forwarder unexpected unwind");
        }

        // run_event_forwarder owns the drain even when stop was requested
        // before this supervisor was first polled. Do not return before the
        // initial receiver has persisted its already-accepted queue.
        if !may_admit_next_worker_operation(&stop_rx) {
            if outcome.is_err() {
                tracing::error!(
                    "Event forwarder panicked during shutdown; draining the remaining queued events"
                );
                let drain_outcome = AssertUnwindSafe(run_event_forwarder_with_receiver(
                    &mut receiver,
                    Arc::clone(&transport),
                    stop_rx.clone(),
                ))
                .catch_unwind()
                .await;
                if let Err(panic) = drain_outcome {
                    receiver
                        .failures
                        .record("Event forwarder unexpected unwind");
                    tracing::error!(
                        "Event forwarder panicked again while draining during shutdown"
                    );
                    std::panic::resume_unwind(panic);
                }
            }
            return;
        }

        if outcome.is_err() {
            tracing::error!("Event forwarder panicked; restarting");
        } else {
            tracing::error!("Event forwarder exited unexpectedly; restarting");
        }
        rustok_telemetry::metrics::record_event_error("server_event_forwarder", "worker_restart");

        // Keep the same receiver alive through backoff. If shutdown arrives,
        // make one final pass with that receiver so its unread queue is drained.
        if !wait_for_forwarder_restart(&mut stop_rx, EVENT_FORWARDER_RESTART_DELAY).await {
            let drain_outcome = AssertUnwindSafe(run_event_forwarder_with_receiver(
                &mut receiver,
                Arc::clone(&transport),
                stop_rx.clone(),
            ))
            .catch_unwind()
            .await;
            if let Err(panic) = drain_outcome {
                receiver
                    .failures
                    .record("Event forwarder unexpected unwind");
                tracing::error!("Event forwarder panicked while draining after shutdown");
                std::panic::resume_unwind(panic);
            }
            return;
        }
    }
}

/// Wait through restart backoff without dropping the supervisor-owned receiver.
/// Returns false when shutdown is signaled or the stop channel is closed.
async fn wait_for_forwarder_restart(stop_rx: &mut watch::Receiver<bool>, delay: Duration) -> bool {
    !wait_for_worker_retry_or_stop(delay, stop_rx).await
}

/// Who may release backpressure slots for envelopes this receiver drains.
///
/// A publish acquires one slot per bus, but every broadcast subscriber sees a
/// copy. Only the primary owner (this forwarder, after durable persistence)
/// releases slots; a failed primary claim refuses startup.
#[derive(Clone)]
enum SlotRelease {
    #[cfg_attr(not(test), allow(dead_code))]
    None,
    #[cfg_attr(not(test), allow(dead_code))]
    Legacy(Arc<BackpressureController>),
    Owned(Arc<BackpressureOwnership>),
}

impl SlotRelease {
    fn release_slots(&self, count: usize) {
        match self {
            SlotRelease::None => {}
            SlotRelease::Legacy(backpressure) => {
                for _ in 0..count {
                    backpressure.release();
                }
            }
            SlotRelease::Owned(ownership) => ownership.release_slots(count),
        }
    }
}

enum ForwarderSubscription {
    Primary(PrimaryEventReceiver),
    #[cfg(test)]
    Test(broadcast::Receiver<EventEnvelope>),
}

struct EventForwarderReceiver {
    receiver: ForwarderSubscription,
    slot_release: SlotRelease,
    failures: RuntimeShutdownFailures,
}

impl EventForwarderReceiver {
    #[cfg(test)]
    fn new(
        receiver: broadcast::Receiver<EventEnvelope>,
        backpressure: Option<Arc<BackpressureController>>,
    ) -> Self {
        Self {
            receiver: ForwarderSubscription::Test(receiver),
            slot_release: match backpressure {
                Some(backpressure) => SlotRelease::Legacy(backpressure),
                None => SlotRelease::None,
            },
            failures: RuntimeShutdownFailures::default(),
        }
    }

    /// Production receiver owns the canonical primary admission gate.
    fn new_primary(receiver: PrimaryEventReceiver, failures: RuntimeShutdownFailures) -> Self {
        let slot_release = SlotRelease::Owned(receiver.ownership());
        Self {
            receiver: ForwarderSubscription::Primary(receiver),
            slot_release,
            failures,
        }
    }

    fn close_admission(&self) {
        match &self.receiver {
            ForwarderSubscription::Primary(receiver) => receiver.close_admission(),
            #[cfg(test)]
            ForwarderSubscription::Test(_) => {}
        }
    }

    fn observe_lag(&self, skipped: u64, consumer_runtime: &EventConsumerRuntime) {
        // Record before releasing permits: successful tail delivery cannot
        // repair a gap in the in-memory queue.
        self.failures.record("Event forwarder broadcast loss");
        self.slot_release.release_slots(skipped as usize);
        consumer_runtime.lagged(skipped);
        rustok_telemetry::metrics::record_event_error("server_event_forwarder", "lagged");
    }

    async fn recv(&mut self) -> std::result::Result<EventEnvelope, broadcast::error::RecvError> {
        match &mut self.receiver {
            ForwarderSubscription::Primary(receiver) => receiver.recv().await,
            #[cfg(test)]
            ForwarderSubscription::Test(receiver) => receiver.recv().await,
        }
    }

    fn try_recv(&mut self) -> std::result::Result<EventEnvelope, broadcast::error::TryRecvError> {
        match &mut self.receiver {
            ForwarderSubscription::Primary(receiver) => receiver.try_recv(),
            #[cfg(test)]
            ForwarderSubscription::Test(receiver) => receiver.try_recv(),
        }
    }
}

impl Drop for EventForwarderReceiver {
    fn drop(&mut self) {
        match &self.receiver {
            ForwarderSubscription::Primary(receiver) => {
                receiver.close_admission();
                if receiver.unread_len() != 0 {
                    self.failures
                        .record("Event forwarder unread queue discarded");
                }
                // PrimaryEventReceiver owns unread slot cleanup.
            }
            #[cfg(test)]
            ForwarderSubscription::Test(receiver) => {
                self.slot_release.release_slots(receiver.len());
            }
        }
    }
}

struct BackpressureSlotGuard(SlotRelease);

impl Drop for BackpressureSlotGuard {
    fn drop(&mut self) {
        self.0.release_slots(1);
    }
}

async fn publish_event_with_retry(
    envelope: EventEnvelope,
    transport: Arc<dyn EventTransport>,
    slot_release: SlotRelease,
) {
    let _slot = BackpressureSlotGuard(slot_release);
    let event_id = envelope.id;
    let event_type = envelope.event.event_type();
    let mut attempt = 0_u64;
    let mut retry_delay = EVENT_FORWARDER_INITIAL_RETRY_DELAY;

    loop {
        attempt += 1;
        let outcome = AssertUnwindSafe(transport.publish(envelope.clone()))
            .catch_unwind()
            .await;
        match outcome {
            Ok(Ok(())) => {
                if attempt > 1 {
                    tracing::info!(
                        event_id = %event_id,
                        event_type,
                        attempts = attempt,
                        "Domain event persisted after forwarder retries"
                    );
                }
                return;
            }
            Ok(Err(_error)) => {
                tracing::warn!(
                    event_id = %event_id,
                    event_type,
                    attempts = attempt,
                    error_code = "event_transport_publish_failed",
                    "Failed to persist domain event; retrying the same envelope"
                );
            }
            Err(_) => {
                tracing::error!(
                    event_id = %event_id,
                    event_type,
                    attempts = attempt,
                    "Event transport panicked; retrying the same envelope"
                );
            }
        }
        rustok_telemetry::metrics::record_event_error("server_event_forwarder", "publish");
        tokio::time::sleep(retry_delay).await;
        retry_delay = retry_delay
            .saturating_mul(2)
            .min(EVENT_FORWARDER_MAX_RETRY_DELAY);
    }
}

#[cfg(test)]
async fn run_event_forwarder(
    mut receiver: EventForwarderReceiver,
    transport: Arc<dyn EventTransport>,
    stop_rx: watch::Receiver<bool>,
) {
    run_event_forwarder_with_receiver(&mut receiver, transport, stop_rx).await;
}

async fn run_event_forwarder_with_receiver(
    receiver: &mut EventForwarderReceiver,
    transport: Arc<dyn EventTransport>,
    mut stop_rx: watch::Receiver<bool>,
) {
    let consumer_runtime = EventConsumerRuntime::new("server_event_forwarder");
    consumer_runtime.restarted("worker_start");
    let mut stopping = !may_admit_next_worker_operation(&stop_rx);

    loop {
        if stopping {
            // Fence publication before observing an empty tail. Observers
            // and retained publisher clones cannot admit work after this.
            receiver.close_admission();
            match receiver.try_recv() {
                Ok(envelope) => {
                    publish_event_with_retry(
                        envelope,
                        Arc::clone(&transport),
                        receiver.slot_release.clone(),
                    )
                    .await;
                }
                Err(broadcast::error::TryRecvError::Lagged(skipped)) => {
                    receiver.observe_lag(skipped, &consumer_runtime);
                    tracing::warn!(
                        skipped,
                        "Server event forwarder lagged while draining its shutdown queue"
                    );
                }
                Err(
                    broadcast::error::TryRecvError::Empty | broadcast::error::TryRecvError::Closed,
                ) => {
                    consumer_runtime.closed();
                    return;
                }
            }
            continue;
        }

        tokio::select! {
            biased;
            changed = stop_rx.changed() => {
                if changed.is_err() || *stop_rx.borrow() {
                    stopping = true;
                }
            }
            received = receiver.recv() => {
                match received {
                    Ok(envelope) => {
                        publish_event_with_retry(
                            envelope,
                            Arc::clone(&transport),
                            receiver.slot_release.clone(),
                        )
                        .await;
                    }
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        receiver.observe_lag(skipped, &consumer_runtime);
                        tracing::warn!(
                            skipped,
                            "Server event forwarder lagged; {skipped} domain events dropped from broadcast queue"
                        );
                    }
                    Err(broadcast::error::RecvError::Closed) => {
                        consumer_runtime.closed();
                        return;
                    }
                }
            }
        }
    }
}

pub fn transactional_event_bus_from_context(ctx: &ServerRuntimeContext) -> TransactionalEventBus {
    tracing::debug!("Resolving TransactionalEventBus from ServerRuntimeContext");
    shared_event_transport(ctx)
        .map(TransactionalEventBus::new_strict)
        .unwrap_or_else(TransactionalEventBus::read_only)
}

fn build_event_bus(ctx: &ServerRuntimeContext, settings: Option<&RustokSettings>) -> EventBus {
    const DEFAULT_WARNING_THRESHOLD: f64 = 0.999;
    const HARD_CAPACITY_THRESHOLD: f64 = 1.0;

    let runtime_capacity = ctx
        .shared_get::<Arc<crate::services::event_transport_factory::EventRuntime>>()
        .map(|runtime| runtime.channel_capacity);
    // The local bus can be obtained before EventRuntime is composed. It keeps
    // the configured capacity and opens publishing when the forwarder starts.
    let channel_capacity = runtime_capacity
        .or_else(|| settings.map(|settings| settings.events.channel_capacity))
        .unwrap_or(128)
        .max(1);

    let backpressure = settings.map(|settings| &settings.events.backpressure);
    let (max_queue_depth, warning_threshold, critical_threshold) = match backpressure
        .filter(|config| config.enabled)
    {
        Some(config) => {
            let configured_max_depth = config.max_queue_depth.max(1);
            let max_queue_depth = configured_max_depth.min(channel_capacity);
            if configured_max_depth > channel_capacity {
                tracing::warn!(
                    configured_max_depth,
                    channel_capacity,
                    "Clamping EventBus backpressure depth to broadcast capacity to prevent lagged event loss"
                );
            }
            (
                max_queue_depth,
                config.warning_threshold,
                config.critical_threshold,
            )
        }
        None => {
            if settings.is_none() {
                tracing::warn!(
                    capacity = channel_capacity,
                    "Rustok settings unavailable while creating EventBus; enforcing the broadcast hard-capacity guard"
                );
            }
            // Disabling configurable backpressure must not disable the hard
            // admission bound: otherwise a slow/unavailable outbox writer can
            // let Tokio overwrite events before the forwarder persists them.
            (
                channel_capacity,
                DEFAULT_WARNING_THRESHOLD,
                HARD_CAPACITY_THRESHOLD,
            )
        }
    };

    tracing::debug!(
        capacity = channel_capacity,
        max_queue_depth,
        configurable_backpressure = backpressure.is_some_and(|config| config.enabled),
        "Building bounded EventBus from runtime context"
    );

    EventBus::with_required_primary(
        channel_capacity,
        BackpressureController::new(BackpressureConfig::new(
            max_queue_depth,
            warning_threshold,
            critical_threshold,
        )),
    )
}

/// Test-only composition for domain acceptance suites. The deployment's Events
/// runtime owns writer admission, delivery workers and transport shutdown.
#[cfg(test)]
pub(crate) async fn with_events_acceptance_runtime<F, Fut>(
    ctx: &ServerRuntimeContext,
    test: F,
) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<
            Output = std::result::Result<(), Box<dyn std::error::Error + Send + Sync>>,
        >,
{
    use crate::services::app_lifecycle::{
        admit_event_writer_for_bootstrap, shutdown_runtime_workers,
    };
    use crate::services::event_transport_factory::build_event_runtime;

    // This fixture explicitly includes the connector in its serving manifest.
    // The normal Events startup still validates the selected profile and route.
    ctx.shared_insert(rustok_events_module::EventModuleSelection::from_slugs([
        "iggy_connector",
    ]));
    crate::services::iggy_connector_settings_service::select_connector_settings(&ctx);
    crate::services::cache_runtime::ensure_cache_service(ctx);
    let run = async {
        let runtime = build_event_runtime(ctx).await?;
        if runtime.delivery_profile != ctx.settings().events.delivery_profile {
            return Err("prepared database selected a different Events profile".into());
        }
        admit_event_writer_for_bootstrap(ctx, &runtime, &StopHandle::ensure(ctx)).await?;
        test().await
    };
    let result = AssertUnwindSafe(run).catch_unwind().await;
    let cleanup = shutdown_runtime_workers(ctx).await;
    match result {
        Ok(result) => {
            cleanup?;
            result
        }
        Err(panic) => {
            if let Err(error) = cleanup {
                tracing::error!(%error, "Events acceptance fixture shutdown failed");
            }
            std::panic::resume_unwind(panic)
        }
    }
}

#[cfg(test)]
pub(crate) fn outbox_test_context(
    db: sea_orm::DatabaseConnection,
    settings: RustokSettings,
) -> ServerRuntimeContext {
    let transport: Arc<dyn EventTransport> =
        Arc::new(rustok_outbox::OutboxTransport::new(db.clone()));
    let ctx = ServerRuntimeContext::new(db, settings);
    ctx.shared_insert(transport);
    ctx
}

#[cfg(test)]
pub(super) fn assert_root_delivery(accepted: &[EventEnvelope], expected: &[&EventEnvelope]) {
    assert_eq!(accepted.len(), expected.len(), "root delivery count");
    for (actual, expected) in accepted.iter().zip(expected) {
        assert_eq!(
            serde_json::to_value(actual).expect("serialize delivered envelope"),
            serde_json::to_value(expected).expect("serialize expected envelope"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{
        EventForwarderHandle, EventForwarderReceiver, SharedEventBus, assert_root_delivery,
        event_bus_from_context, run_event_forwarder, transactional_event_bus_from_context,
    };
    use crate::common::settings::RustokSettings;
    use crate::services::server_runtime_context::ServerRuntimeContext;
    use rustok_core::EventBus;
    use rustok_core::events::{
        BackpressureConfig, BackpressureController, EventTransport, ReliabilityLevel,
    };
    use sea_orm::Database;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    use std::time::Duration;
    use tokio::sync::watch;

    #[tokio::test]
    async fn event_forwarder_handle_reports_terminal_task() {
        let (stop_tx, _stop_rx) = watch::channel(false);
        let handle = EventForwarderHandle::new(tokio::spawn(std::future::pending()), stop_tx);
        assert!(handle.is_running());

        handle.abort();
        tokio::task::yield_now().await;

        assert!(!handle.is_running());
    }

    #[test]
    fn shared_event_bus_clone_preserves_reference() {
        let bus = Arc::new(EventBus::default());
        let shared = SharedEventBus(Arc::clone(&bus));
        let cloned = shared.clone();
        assert!(Arc::ptr_eq(&shared.0, &cloned.0));
    }

    #[tokio::test]
    async fn event_forwarder_retries_and_drains_before_releasing_backpressure() {
        use async_trait::async_trait;
        use rustok_events::{DomainEvent, EventEnvelope};
        use uuid::Uuid;

        struct FlakyTransport {
            attempts: AtomicUsize,
            accepted: Mutex<Vec<EventEnvelope>>,
        }

        #[async_trait]
        impl EventTransport for FlakyTransport {
            async fn publish(&self, envelope: EventEnvelope) -> rustok_core::Result<()> {
                let attempt = self.attempts.fetch_add(1, Ordering::SeqCst);
                if attempt == 0 {
                    return Err(rustok_core::Error::External(
                        "temporary outbox failure".to_owned(),
                    ));
                }
                self.accepted.lock().unwrap().push(envelope);
                Ok(())
            }

            fn reliability_level(&self) -> ReliabilityLevel {
                ReliabilityLevel::InMemory
            }

            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
        }

        let backpressure = BackpressureController::new(BackpressureConfig::new(8, 0.5, 0.75));
        let bus = EventBus::with_backpressure(8, backpressure);
        let receiver = EventForwarderReceiver::new(bus.subscribe(), bus.backpressure());
        let transport = Arc::new(FlakyTransport {
            attempts: AtomicUsize::new(0),
            accepted: Mutex::new(vec![]),
        });
        let (stop_tx, stop_rx) = watch::channel(false);
        let task = tokio::spawn(run_event_forwarder(receiver, transport.clone(), stop_rx));

        let tenant_id = Uuid::new_v4();
        let envelope =
            EventEnvelope::new(tenant_id, None, DomainEvent::TenantUpdated { tenant_id });
        bus.publish_envelope(envelope.clone())
            .expect("event should enter the in-memory bus");

        // Stop immediately: the forwarder must still retry and persist the
        // already-accepted envelope before it exits.
        stop_tx.send_replace(true);
        tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .expect("forwarder should drain its accepted queue")
            .expect("forwarder task should join");

        assert_eq!(transport.attempts.load(Ordering::SeqCst), 2);
        assert_root_delivery(&transport.accepted.lock().unwrap(), &[&envelope]);
        assert_eq!(
            bus.backpressure()
                .expect("backpressure enabled")
                .current_depth(),
            0
        );
    }

    #[tokio::test]
    async fn default_event_bus_enforces_the_broadcast_hard_capacity_bound() {
        use rustok_events::{DomainEvent, EventEnvelope};
        use uuid::Uuid;

        let db = Database::connect("sqlite::memory:")
            .await
            .expect("connect sqlite");
        let mut settings = RustokSettings::default();
        settings.events.channel_capacity = 2;
        let ctx = ServerRuntimeContext::new(db, settings);
        let bus = super::build_event_bus(&ctx, Some(ctx.settings()));
        let mut receiver = bus.subscribe_primary().unwrap();

        let first_tenant = Uuid::new_v4();
        let first = EventEnvelope::new(
            first_tenant,
            None,
            DomainEvent::TenantUpdated {
                tenant_id: first_tenant,
            },
        );
        let second_tenant = Uuid::new_v4();
        let second = EventEnvelope::new(
            second_tenant,
            None,
            DomainEvent::TenantUpdated {
                tenant_id: second_tenant,
            },
        );
        let third_tenant = Uuid::new_v4();
        let third = EventEnvelope::new(
            third_tenant,
            None,
            DomainEvent::TenantUpdated {
                tenant_id: third_tenant,
            },
        );

        bus.publish_envelope(first.clone()).unwrap();
        bus.publish_envelope(second.clone()).unwrap();
        assert!(
            bus.publish_envelope(third).is_err(),
            "disabled soft backpressure must still reject before the broadcast ring overwrites"
        );
        assert_eq!(receiver.recv().await.unwrap().id, first.id);
        assert_eq!(receiver.recv().await.unwrap().id, second.id);
        assert_eq!(
            bus.backpressure()
                .expect("hard capacity guard is always installed")
                .current_depth(),
            2
        );
    }

    #[tokio::test]
    async fn primary_forwarder_closes_admission_before_draining_and_releases_unread_tail() {
        use rustok_events::{DomainEvent, EventEnvelope};
        use uuid::Uuid;

        let bus = EventBus::with_required_primary(
            4,
            BackpressureController::new(BackpressureConfig::new(4, 0.5, 1.0)),
        );
        let _observer = bus.subscribe();
        let tenant_id = Uuid::new_v4();
        let event =
            || EventEnvelope::new(tenant_id, None, DomainEvent::TenantUpdated { tenant_id });
        assert!(bus.publish_envelope(event()).is_err());
        let failures = super::RuntimeShutdownFailures::default();
        let mut receiver =
            EventForwarderReceiver::new_primary(bus.subscribe_primary().unwrap(), failures);
        bus.publish_envelope(event()).unwrap();
        bus.publish_envelope(event()).unwrap();
        let _admitted = receiver.recv().await.unwrap();
        let slot = super::BackpressureSlotGuard(receiver.slot_release.clone());
        receiver.close_admission();
        assert!(bus.publish_envelope(event()).is_err());
        assert!(bus.subscribe_primary().is_err());
        drop(receiver);
        assert_eq!(bus.backpressure().unwrap().current_depth(), 1);
        assert!(
            bus.subscribe_primary().is_err(),
            "old in-flight slot still owns its claim"
        );
        drop(slot);
        assert_eq!(bus.backpressure().unwrap().current_depth(), 0);
        let mut successor = bus.subscribe_primary().unwrap();
        let next = event();
        bus.publish_envelope(next.clone()).unwrap();
        assert_eq!(successor.recv().await.unwrap().id, next.id);
        successor.ownership().release();
        assert_eq!(bus.backpressure().unwrap().current_depth(), 0);
    }

    #[tokio::test]
    async fn forwarder_stays_live_until_in_flight_producers_finish() {
        use async_trait::async_trait;
        use rustok_events::{DomainEvent, EventEnvelope};
        use uuid::Uuid;

        struct RecordingTransport {
            accepted: Mutex<Vec<EventEnvelope>>,
        }

        #[async_trait]
        impl EventTransport for RecordingTransport {
            async fn publish(&self, envelope: EventEnvelope) -> rustok_core::Result<()> {
                self.accepted.lock().unwrap().push(envelope);
                Ok(())
            }

            fn reliability_level(&self) -> ReliabilityLevel {
                ReliabilityLevel::InMemory
            }

            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
        }

        let backpressure = BackpressureController::new(BackpressureConfig::new(8, 0.7, 1.0));
        let bus = Arc::new(EventBus::with_backpressure(8, backpressure));
        let receiver = EventForwarderReceiver::new(bus.subscribe(), bus.backpressure());
        let transport = Arc::new(RecordingTransport {
            accepted: Mutex::new(vec![]),
        });
        let (forwarder_stop_tx, forwarder_stop_rx) = watch::channel(false);
        let forwarder = tokio::spawn(run_event_forwarder(
            receiver,
            transport.clone(),
            forwarder_stop_rx,
        ));

        // Simulate the global worker stop arriving while a producer still owns
        // an in-flight operation. The forwarder must not consume that signal;
        // it is stopped only after the producer has published and joined.
        let (producer_stop_tx, mut producer_stop_rx) = watch::channel(false);
        let producer_bus = Arc::clone(&bus);
        let producer = tokio::spawn(async move {
            producer_stop_rx.changed().await.unwrap();
            let tenant_id = Uuid::new_v4();
            let envelope =
                EventEnvelope::new(tenant_id, None, DomainEvent::TenantUpdated { tenant_id });
            producer_bus.publish_envelope(envelope.clone()).unwrap();
            envelope
        });

        producer_stop_tx.send_replace(true);
        let envelope = producer.await.unwrap();
        forwarder_stop_tx.send_replace(true);
        tokio::time::timeout(Duration::from_secs(3), forwarder)
            .await
            .expect("forwarder should drain after producer completion")
            .expect("forwarder task should join");

        assert_root_delivery(&transport.accepted.lock().unwrap(), &[&envelope]);
        assert_eq!(
            bus.backpressure()
                .expect("hard capacity guard")
                .current_depth(),
            0
        );
    }

    #[tokio::test]
    async fn supervisor_drains_initial_queue_when_stop_precedes_first_poll() {
        use async_trait::async_trait;
        use rustok_events::{DomainEvent, EventEnvelope};
        use uuid::Uuid;

        struct RecordingTransport {
            accepted: Mutex<Vec<EventEnvelope>>,
        }

        #[async_trait]
        impl EventTransport for RecordingTransport {
            async fn publish(&self, envelope: EventEnvelope) -> rustok_core::Result<()> {
                self.accepted.lock().unwrap().push(envelope);
                Ok(())
            }

            fn reliability_level(&self) -> ReliabilityLevel {
                ReliabilityLevel::InMemory
            }

            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
        }

        let backpressure = BackpressureController::new(BackpressureConfig::new(8, 0.7, 1.0));
        let bus = Arc::new(EventBus::with_backpressure(8, backpressure));
        let initial_receiver = EventForwarderReceiver::new(bus.subscribe(), bus.backpressure());
        let tenant_id = Uuid::new_v4();
        let envelope =
            EventEnvelope::new(tenant_id, None, DomainEvent::TenantUpdated { tenant_id });
        bus.publish_envelope(envelope.clone())
            .expect("the pre-subscribed receiver accepts the event");

        let transport = Arc::new(RecordingTransport {
            accepted: Mutex::new(vec![]),
        });
        let (stop_tx, stop_rx) = watch::channel(true);
        let task = tokio::spawn(super::supervise_event_forwarder(
            bus.clone(),
            transport.clone(),
            stop_rx,
            initial_receiver,
        ));

        tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .expect("supervisor should drain before exiting")
            .expect("supervisor task should join");
        assert_root_delivery(&transport.accepted.lock().unwrap(), &[&envelope]);
        assert_eq!(
            bus.backpressure()
                .expect("hard capacity guard")
                .current_depth(),
            0
        );
        drop(stop_tx);
    }

    #[tokio::test]
    async fn forwarder_queue_loss_survives_successful_tail_and_repeated_host_drain() {
        use async_trait::async_trait;
        use rustok_events::{DomainEvent, EventEnvelope};
        use uuid::Uuid;

        struct RecordingTransport(Mutex<Vec<EventEnvelope>>);

        #[async_trait]
        impl EventTransport for RecordingTransport {
            async fn publish(&self, envelope: EventEnvelope) -> rustok_core::Result<()> {
                self.0.lock().unwrap().push(envelope);
                Ok(())
            }

            fn reliability_level(&self) -> ReliabilityLevel {
                ReliabilityLevel::InMemory
            }

            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
        }

        for stopping in [false, true] {
            let ctx = ServerRuntimeContext::new(
                sea_orm::DatabaseConnection::default(),
                RustokSettings::default(),
            );
            // Bypass normal publisher admission to exercise a defensive
            // broadcast loss branch deterministically.
            let (sender, receiver) = tokio::sync::broadcast::channel(1);
            let mut receiver = EventForwarderReceiver::new(receiver, None);
            receiver.failures = super::RuntimeShutdownFailures::ensure(&ctx);
            let tenant_id = Uuid::new_v4();
            let lost =
                EventEnvelope::new(tenant_id, None, DomainEvent::TenantUpdated { tenant_id });
            let tail =
                EventEnvelope::new(tenant_id, None, DomainEvent::TenantUpdated { tenant_id });
            sender.send(lost).expect("first event");
            sender.send(tail.clone()).expect("overwrite first event");

            let transport = Arc::new(RecordingTransport(Mutex::new(Vec::new())));
            let (stop_tx, stop_rx) = watch::channel(stopping);
            let worker = tokio::spawn(run_event_forwarder(receiver, transport.clone(), stop_rx));
            ctx.shared_insert(EventForwarderHandle::new(worker, stop_tx));
            if !stopping {
                tokio::time::timeout(Duration::from_secs(2), async {
                    while transport.0.lock().unwrap().is_empty() {
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .expect("live receive branch persists tail");
            }
            for _ in 0..2 {
                let error = crate::services::app_lifecycle::shutdown_runtime_workers(&ctx)
                    .await
                    .expect_err("lost event cannot be reported as clean shutdown");
                assert!(error.to_string().contains("Event forwarder broadcast loss"));
            }
            assert_root_delivery(&transport.0.lock().unwrap(), &[&tail]);
        }
    }

    #[tokio::test]
    async fn restart_backoff_keeps_a_receiver_and_drains_when_shutdown_arrives() {
        use async_trait::async_trait;
        use rustok_events::{DomainEvent, EventEnvelope};
        use uuid::Uuid;

        struct RecordingTransport {
            accepted: Mutex<Vec<EventEnvelope>>,
        }

        #[async_trait]
        impl EventTransport for RecordingTransport {
            async fn publish(&self, envelope: EventEnvelope) -> rustok_core::Result<()> {
                self.accepted.lock().unwrap().push(envelope);
                Ok(())
            }

            fn reliability_level(&self) -> ReliabilityLevel {
                ReliabilityLevel::InMemory
            }

            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
        }

        let bus = Arc::new(EventBus::with_backpressure(
            8,
            BackpressureController::new(BackpressureConfig::new(8, 0.7, 1.0)),
        ));
        let mut receiver = super::EventForwarderReceiver::new(bus.subscribe(), bus.backpressure());
        let (stop_tx, mut stop_rx) = watch::channel(false);
        let mut restart = Box::pin(super::wait_for_forwarder_restart(
            &mut stop_rx,
            Duration::from_secs(5),
        ));

        // Poll once so the backoff wait is active while the supervisor-owned
        // receiver remains subscribed to the broadcast bus.
        tokio::select! {
            biased;
            _ = &mut restart => panic!("restart backoff should still be pending"),
            _ = tokio::task::yield_now() => {}
        }

        let tenant_id = Uuid::new_v4();
        let envelope =
            EventEnvelope::new(tenant_id, None, DomainEvent::TenantUpdated { tenant_id });
        bus.publish_envelope(envelope.clone())
            .expect("restart backoff must retain a bounded receiver");
        stop_tx.send_replace(true);

        assert!(!restart.await, "shutdown should interrupt restart backoff");
        let transport = Arc::new(RecordingTransport {
            accepted: Mutex::new(vec![]),
        });
        tokio::time::timeout(
            Duration::from_secs(3),
            super::run_event_forwarder_with_receiver(
                &mut receiver,
                transport.clone(),
                stop_rx.clone(),
            ),
        )
        .await
        .expect("shutdown iteration should drain the restart receiver");

        assert_root_delivery(&transport.accepted.lock().unwrap(), &[&envelope]);
        assert_eq!(
            bus.backpressure()
                .expect("hard capacity guard")
                .current_depth(),
            0
        );
    }

    #[tokio::test]
    async fn restart_wait_rejects_already_observed_shutdown() {
        let (stop_tx, mut stop_rx) = watch::channel(false);
        stop_tx.send_replace(true);
        assert!(*stop_rx.borrow_and_update());
        let restart = tokio::time::timeout(
            Duration::from_secs(1),
            super::wait_for_forwarder_restart(&mut stop_rx, Duration::from_secs(60)),
        )
        .await
        .expect("already observed shutdown must not wait for the retry timer");
        assert!(!restart);
    }

    #[tokio::test]
    async fn restart_wait_stops_when_stop_sender_is_dropped() {
        let (stop_tx, mut stop_rx) = watch::channel(false);
        drop(stop_tx);

        assert!(
            !super::wait_for_forwarder_restart(&mut stop_rx, Duration::from_secs(5)).await,
            "a closed stop channel must not trigger a tight restart loop"
        );
    }

    #[tokio::test]
    async fn event_bus_from_context_is_idempotent() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("connect sqlite");
        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());
        ctx.shared_insert::<Arc<dyn EventTransport>>(Arc::new(
            rustok_core::events::MemoryTransport::new(),
        ));

        let bus1 = event_bus_from_context(&ctx);
        let bus2 = event_bus_from_context(&ctx);

        assert!(Arc::ptr_eq(&bus1.stats(), &bus2.stats()));
        assert!(ctx.shared_get::<SharedEventBus>().is_some());
        assert!(ctx.shared_get::<EventForwarderHandle>().is_some());
    }

    #[tokio::test]
    async fn event_bus_from_context_subscribes_before_returning_to_publishers() {
        use async_trait::async_trait;
        use rustok_core::events::{EventEnvelope, EventTransport, ReliabilityLevel};
        use rustok_events::DomainEvent;
        use uuid::Uuid;

        struct RecordingTransport {
            accepted: Mutex<Vec<EventEnvelope>>,
        }

        #[async_trait]
        impl EventTransport for RecordingTransport {
            async fn publish(&self, envelope: EventEnvelope) -> rustok_core::Result<()> {
                self.accepted.lock().unwrap().push(envelope);
                Ok(())
            }

            fn reliability_level(&self) -> ReliabilityLevel {
                ReliabilityLevel::InMemory
            }

            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
        }

        let db = Database::connect("sqlite::memory:")
            .await
            .expect("connect sqlite");
        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());
        let transport = Arc::new(RecordingTransport {
            accepted: Mutex::new(vec![]),
        });
        let transport_trait: Arc<dyn EventTransport> = transport.clone();
        ctx.shared_insert(transport_trait);

        let bus = event_bus_from_context(&ctx);
        let tenant_id = Uuid::new_v4();
        let envelope =
            EventEnvelope::new(tenant_id, None, DomainEvent::TenantUpdated { tenant_id });
        bus.publish_envelope(envelope.clone())
            .expect("forwarder receiver must be installed before the bus is returned");

        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if !transport.accepted.lock().unwrap().is_empty() {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("forwarder should persist the first event");

        let task =
            super::take_forwarder_task_for_shutdown(&ctx).expect("forwarder should be registered");
        tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .expect("forwarder should drain and stop")
            .expect("forwarder task should join");
        assert_root_delivery(&transport.accepted.lock().unwrap(), &[&envelope]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn early_callers_cannot_install_a_writer_under_contention() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("connect sqlite");
        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());
        let start = Arc::new(tokio::sync::Barrier::new(32));
        let mut tasks = Vec::new();
        for _ in 0..32 {
            let ctx = ctx.clone();
            let start = Arc::clone(&start);
            tasks.push(tokio::spawn(async move {
                start.wait().await;
                assert!(super::shared_event_transport(&ctx).is_none());
                assert_eq!(
                    transactional_event_bus_from_context(&ctx).reliability_level(),
                    None
                );
                let bus = event_bus_from_context(&ctx);
                let tenant_id = uuid::Uuid::new_v4();
                let envelope = rustok_events::EventEnvelope::new(
                    tenant_id,
                    None,
                    rustok_events::DomainEvent::TenantUpdated { tenant_id },
                );
                assert!(bus.publish_envelope(envelope).is_err());
            }));
        }

        for task in tasks {
            task.await.expect("transport resolver task must join");
        }
        assert!(ctx.shared_get::<Arc<dyn EventTransport>>().is_none());
        assert!(ctx.shared_get::<EventForwarderHandle>().is_none());

        let configured = rustok_core::events::MemoryTransport::with_capacity(8);
        let mut delivered = configured.subscribe();
        ctx.shared_insert::<Arc<dyn EventTransport>>(Arc::new(configured));
        let bus = event_bus_from_context(&ctx);
        let tenant_id = uuid::Uuid::new_v4();
        let envelope = rustok_events::EventEnvelope::new(
            tenant_id,
            None,
            rustok_events::DomainEvent::TenantUpdated { tenant_id },
        );
        bus.publish_envelope(envelope.clone())
            .expect("forwarder must accept events after writer registration");
        let received = tokio::time::timeout(Duration::from_secs(3), delivered.recv())
            .await
            .expect("forwarder must deliver to the registered transport")
            .expect("registered transport must report the delivered event");
        assert_root_delivery(&[received], &[&envelope]);
    }

    #[tokio::test]
    async fn durable_writer_requires_transaction_capability_not_just_reliability() {
        struct BrokerOnly;
        #[async_trait::async_trait]
        impl EventTransport for BrokerOnly {
            async fn publish(
                &self,
                _envelope: rustok_core::events::EventEnvelope,
            ) -> rustok_core::Result<()> {
                Ok(())
            }
            fn reliability_level(&self) -> rustok_core::events::ReliabilityLevel {
                rustok_core::events::ReliabilityLevel::Streaming
            }
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
        }

        let db = Database::connect("sqlite::memory:").await.unwrap();
        let ctx = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        assert!(!super::durable_transactional_writer_available(&ctx));
        let broker: Arc<dyn EventTransport> = Arc::new(BrokerOnly);
        ctx.shared_insert(broker);
        assert!(!super::durable_transactional_writer_available(&ctx));
        let memory: Arc<dyn EventTransport> =
            Arc::new(rustok_core::events::MemoryTransport::with_capacity(8));
        ctx.shared_insert(memory);
        assert!(!super::durable_transactional_writer_available(&ctx));
        let outbox: Arc<dyn EventTransport> = Arc::new(rustok_outbox::OutboxTransport::new(db));
        ctx.shared_insert(outbox.clone());
        assert!(
            !super::durable_transactional_writer_available(&ctx),
            "a standalone transport is not an admitted Events runtime"
        );

        // Exercise capability checks on the admitted graph, including its
        // precedence over the standalone writer. No network is needed.
        for (transport, expected) in [
            (Arc::new(BrokerOnly) as Arc<dyn EventTransport>, false),
            (outbox, true),
        ] {
            ctx.shared_insert(Arc::new(super::EventRuntime {
                delivery_profile: crate::common::settings::EventDeliveryProfile::Outbox,
                iggy_mode: None,
                iggy_consumer_runtime: None,
                transport,
                listener_bus: EventBus::new(),
                relay_config: None,
                outbox_retention: None,
                owner_receipt_retention: None,
                channel_capacity: 8,
                relay_fallback_active: false,
            }));
            assert_eq!(
                super::durable_transactional_writer_available(&ctx),
                expected
            );
        }
    }

    #[tokio::test]
    async fn transactional_transport_respects_preinstalled_owner() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("connect sqlite");
        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());
        let configured: Arc<dyn EventTransport> =
            Arc::new(rustok_core::events::MemoryTransport::with_capacity(8));
        ctx.shared_insert(configured.clone());

        let _tx_bus = transactional_event_bus_from_context(&ctx);
        let selected = super::shared_event_transport(&ctx).unwrap();
        assert!(
            Arc::ptr_eq(&selected, &configured),
            "publisher resolution must reuse the configured event transport"
        );
    }

    #[tokio::test]
    async fn transactional_write_without_admitted_events_is_rejected() {
        use sea_orm::TransactionTrait;

        let db = Database::connect("sqlite::memory:")
            .await
            .expect("connect sqlite");
        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());

        let tx_bus = transactional_event_bus_from_context(&ctx);
        let transaction = ctx.db().begin().await.unwrap();
        let tenant_id = uuid::Uuid::new_v4();
        let error = tx_bus
            .publish_in_tx(
                &transaction,
                tenant_id,
                None,
                rustok_events::DomainEvent::TenantUpdated { tenant_id },
            )
            .await
            .unwrap_err();
        assert!(error.to_string().contains("host-selected writer"));
        transaction.rollback().await.unwrap();
        assert!(ctx.shared_get::<Arc<dyn EventTransport>>().is_none());
    }
}
