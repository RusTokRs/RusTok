//! Acknowledged local module delivery for the existing listener bus.
//!
//! This is not a second queue: OutboxRelay retains durable work and retries until every
//! matching root or sealed-family handler has completed. Remote cursor consumers remain
//! transport-owned.

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{
    Arc, RwLock, Weak,
    atomic::{AtomicBool, Ordering},
};
use std::time::Instant;

use futures::FutureExt;
use rustok_events::{ContractEventEnvelope, ContractEventPayload};
use tokio::sync::{OwnedRwLockReadGuard, RwLock as AsyncRwLock, Semaphore};
use tokio::task::JoinSet;

use super::{
    DispatcherConfig, EventBus, EventDispatcher, EventEnvelope, EventHandler, EventTransport,
    ReliabilityLevel,
};
use crate::{Error, Result};

pub(super) type ContractListenerRegistry = Arc<RwLock<Option<Weak<ContractListenerSet>>>>;

pub(super) struct ContractListenerSet {
    handlers: Vec<Arc<dyn EventHandler>>,
    config: DispatcherConfig,
    active: AtomicBool,
    delivery_drain: Arc<AsyncRwLock<()>>,
    capacity: Arc<Semaphore>,
    pub(super) handler_capacity: Arc<Semaphore>,
}

impl fmt::Debug for ContractListenerSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ContractListenerSet")
            .field("handler_count", &self.handlers.len())
            .field("active", &self.active.load(Ordering::Acquire))
            .finish()
    }
}

// Callback panics are acknowledged delivery failures. Do not copy panic
// payloads into returned errors or durable failure records.
fn callback_panic(event_type: &str, stage: &'static str) -> Error {
    rustok_telemetry::metrics::record_event_error(event_type, stage);
    tracing::error!(event_type, stage, "Acknowledged module callback panicked");
    Error::External(format!("acknowledged module callback panicked: {stage}"))
}

fn checked_match(event_type: &str, matches: impl FnOnce() -> bool) -> Result<bool> {
    catch_unwind(AssertUnwindSafe(matches))
        .map_err(|_| callback_panic(event_type, "listener_predicate_panic"))
}

async fn handle_root_handler(
    handler: Arc<dyn EventHandler>,
    envelope: EventEnvelope,
    config: &DispatcherConfig,
) -> Result<()> {
    let event_type = envelope.event.event_type();
    // Includes handle(), name() and on_error(). No inline panic retry:
    // durable replay owns ambiguous partial effects.
    AssertUnwindSafe(async { EventDispatcher::handle_with_retry(handler, envelope, config).await })
        .catch_unwind()
        .await
        .map_err(|_| callback_panic(event_type, "root_handler_panic"))?
}

async fn handle_sealed_handler(
    handler: &dyn EventHandler,
    envelope: &ContractEventEnvelope,
) -> Result<()> {
    let event_type = envelope.event_type();
    AssertUnwindSafe(async {
        let handler_name = handler.name();
        let started = Instant::now();
        let result = handler.handle_contract(envelope).await;
        rustok_telemetry::metrics::record_event_dispatched(event_type, handler_name);
        rustok_telemetry::metrics::record_event_processing_duration(
            event_type,
            handler_name,
            started.elapsed().as_secs_f64(),
        );
        if result.is_err() {
            rustok_telemetry::metrics::record_event_error(event_type, handler_name);
        }
        result
    })
    .catch_unwind()
    .await
    .map_err(|_| callback_panic(event_type, "sealed_handler_panic"))?
}

impl ContractListenerSet {
    pub(super) fn close(&self) {
        self.active.store(false, Ordering::Release);
    }

    /// Admission is nonblocking; the writer is reserved for shutdown.
    /// Check active after acquiring the guard so close cannot miss a delivery.
    fn admit_delivery(&self) -> Result<Arc<OwnedRwLockReadGuard<()>>> {
        let guard = Arc::clone(&self.delivery_drain)
            .try_read_owned()
            .map_err(|_| Error::External("module listeners are draining".to_owned()))?;
        self.require_active()?;
        Ok(Arc::new(guard))
    }

    pub(super) async fn drain(&self) {
        self.close();
        // Every admitted direct delivery (including spawned root handlers)
        // retains a read guard until its future actually finishes or drops.
        let _guard = self.delivery_drain.write().await;
    }

    fn require_active(&self) -> Result<()> {
        if !self.active.load(Ordering::Acquire) {
            return Err(Error::External(
                "module listeners are not running".to_owned(),
            ));
        }
        Ok(())
    }

    fn matching_contract_handlers(
        &self,
        event_type: &str,
        payload: &ContractEventPayload,
    ) -> Result<Vec<&Arc<dyn EventHandler>>> {
        let mut handlers = Vec::new();
        // Inspect every predicate before effects, including broker preflight.
        for handler in &self.handlers {
            if checked_match(event_type, || handler.handles_contract(payload))? {
                handlers.push(handler);
            }
        }
        Ok(handlers)
    }

    /// Delivers a root event through the same registered module handlers as the
    /// broadcast dispatcher, but waits for every matching handler before allowing
    /// the outbox relay to acknowledge the event.
    async fn deliver_root(self: &Arc<Self>, envelope: &EventEnvelope) -> Result<()> {
        let delivery = self.admit_delivery()?;
        let mut handlers = Vec::new();
        for handler in &self.handlers {
            if checked_match(envelope.event.event_type(), || {
                handler.handles(&envelope.event)
            })? {
                handlers.push(Arc::clone(handler));
            }
        }
        if handlers.is_empty() {
            return self.require_active();
        }

        // Refuse rather than queueing unbounded durable work in memory. The
        // outbox keeps ownership and retries when the local dispatcher is busy.
        let delivery_permit = Arc::new(Arc::clone(&self.capacity).try_acquire_owned().map_err(
            |_| Error::External("root module listener capacity is exhausted".to_owned()),
        )?);

        if self.config.fail_fast {
            for handler in handlers {
                self.require_active()?;
                let _handler_permit = Arc::clone(&self.handler_capacity)
                    .acquire_owned()
                    .await
                    .map_err(|_| Error::External("root handler capacity is closed".to_owned()))?;
                self.require_active()?;
                handle_root_handler(handler, envelope.clone(), &self.config).await?;
            }
        } else {
            let mut tasks = JoinSet::new();
            for handler in handlers {
                let listener_set = Arc::clone(self);
                let handler_capacity = Arc::clone(&self.handler_capacity);
                let config = self.config.clone();
                let envelope = envelope.clone();
                let delivery = Arc::clone(&delivery);
                let delivery_permit = Arc::clone(&delivery_permit);
                tasks.spawn(async move {
                    // A cancelled publisher aborts the JoinSet, but abort is
                    // cooperative. Keep admission and capacity until this
                    // child actually exits, including cancellation cleanup.
                    let _delivery = delivery;
                    let _delivery_permit = delivery_permit;
                    let _handler_permit = handler_capacity.acquire_owned().await.map_err(|_| {
                        Error::External("root handler capacity is closed".to_owned())
                    })?;
                    listener_set.require_active()?;
                    handle_root_handler(handler, envelope, &config).await
                });
            }

            let mut first_error = None;
            while let Some(result) = tasks.join_next().await {
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        if first_error.is_none() {
                            first_error = Some(error);
                        }
                    }
                    Err(error) => {
                        if first_error.is_none() {
                            first_error = Some(Error::External(format!(
                                "root event handler task failed: {error}"
                            )));
                        }
                    }
                }
            }
            if let Some(error) = first_error {
                return Err(error);
            }
        }

        // If shutdown raced an in-flight idempotent projection, retain durable
        // work rather than acknowledging an ambiguous handoff.
        self.require_active()
    }

    async fn deliver(self: &Arc<Self>, envelope: &ContractEventEnvelope) -> Result<()> {
        let _delivery = self.admit_delivery()?;
        let payload = envelope.payload().map_err(invalid_envelope)?;
        let handlers = self.matching_contract_handlers(envelope.event_type(), payload)?;
        if handlers.is_empty() {
            return Err(Error::External(format!(
                "no module listener accepts sealed event `{}`",
                envelope.event_type()
            )));
        }
        // Refuse rather than creating an unbounded in-memory queue. The same canonical
        // outbox envelope remains pending and its configured relay policy owns retry.
        let _permit = Arc::clone(&self.capacity)
            .try_acquire_owned()
            .map_err(|_| {
                Error::External("sealed module listener capacity is exhausted".to_owned())
            })?;
        for handler in handlers {
            self.require_active()?;
            let _handler_permit = Arc::clone(&self.handler_capacity)
                .acquire_owned()
                .await
                .map_err(|_| {
                    Error::External("sealed module handler capacity is closed".to_owned())
                })?;
            self.require_active()?;
            handle_sealed_handler(handler.as_ref(), envelope).await?;
        }
        // If shutdown raced an in-flight idempotent projection, retain durable work instead
        // of acknowledging an ambiguous handoff. Replay refetches current state again.
        self.require_active()
    }
}

/// Owned by the dispatch task, so normal exit, abort and unwind close the binding.
pub(super) struct ContractListenerRegistration {
    pub(super) state: Arc<ContractListenerSet>,
}

impl Drop for ContractListenerRegistration {
    fn drop(&mut self) {
        self.state.close();
    }
}

impl EventBus {
    pub(super) fn bind_contract_listeners(
        &self,
        handlers: Vec<Arc<dyn EventHandler>>,
        config: DispatcherConfig,
    ) -> Result<ContractListenerRegistration> {
        if config.max_concurrent > Semaphore::MAX_PERMITS {
            return Err(Error::Validation(
                "module listener concurrency exceeds the supported semaphore bound".to_owned(),
            ));
        }
        let mut registry = self
            .contract_listeners
            .write()
            .map_err(|_| poisoned_registry())?;
        if let Some(state) = registry.as_ref().and_then(Weak::upgrade) {
            if state.active.load(Ordering::Acquire) {
                return Err(Error::External(
                    "module listeners are already bound to this bus".to_owned(),
                ));
            }
            // Never replace a closed registry while its acknowledged work
            // still owns admission. Closure is terminal; no new work can
            // pass require_active on this old state.
            let _drained = state.delivery_drain.try_write().map_err(|_| {
                Error::External("previous module listeners are still draining".to_owned())
            })?;
        }
        let max_concurrent = config.max_concurrent.max(1);
        let state = Arc::new(ContractListenerSet {
            handlers,
            config,
            active: AtomicBool::new(true),
            delivery_drain: Arc::new(AsyncRwLock::new(())),
            capacity: Arc::new(Semaphore::new(max_concurrent)),
            handler_capacity: Arc::new(Semaphore::new(max_concurrent)),
        });
        // The bus must not retain handlers that can themselves own an EventBus clone.
        // Only the running registration/dispatcher owns this set; avoid an Arc cycle.
        *registry = Some(Arc::downgrade(&state));
        Ok(ContractListenerRegistration { state })
    }

    /// Refuses local delivery until the host has bound a live module listener registry.
    /// This check is performed before irreversible remote publication.
    pub fn ensure_local_listeners_running(&self) -> Result<()> {
        self.contract_listener_set()?.require_active()
    }

    fn contract_listener_set(&self) -> Result<Arc<ContractListenerSet>> {
        self.contract_listeners
            .read()
            .map_err(|_| poisoned_registry())?
            .as_ref()
            .and_then(Weak::upgrade)
            .ok_or_else(|| {
                Error::External("module listeners are not bound to the delivery bus".to_owned())
            })
    }

    /// Queries a running explicit registry, not root broadcast subscriber counts.
    /// An unavailable registry is an error even for a remotely consumed family, so startup
    /// cannot accidentally skip a required local handler before registration completes.
    pub fn has_contract_handler(&self, envelope: &ContractEventEnvelope) -> Result<bool> {
        let payload = envelope.payload().map_err(invalid_envelope)?;
        let state = self.contract_listener_set()?;
        state.require_active()?;
        let matched = !state
            .matching_contract_handlers(envelope.event_type(), payload)?
            .is_empty();
        state.require_active()?;
        Ok(matched)
    }

    /// Delivers a root envelope and waits for every matching module handler.
    /// This acknowledged path is used by the durable outbox relay.
    pub async fn publish_root_envelope_and_wait(&self, envelope: EventEnvelope) -> Result<()> {
        envelope
            .validate_registered_schema()
            .map_err(|error| Error::Validation(error.to_string()))?;
        let state = self.contract_listener_set()?;
        state.deliver_root(&envelope).await?;
        self.record_root_published(&envelope);
        Ok(())
    }

    /// Delivers the unchanged sealed envelope and awaits all matching module handlers.
    /// Root envelopes use the same acknowledged local-delivery boundary.
    pub async fn publish_contract_envelope(&self, envelope: ContractEventEnvelope) -> Result<()> {
        let payload = envelope.payload().map_err(invalid_envelope)?;
        if matches!(payload, ContractEventPayload::Root(_)) {
            return self
                .publish_root_envelope_and_wait(
                    envelope.into_root_envelope().map_err(invalid_envelope)?,
                )
                .await;
        }
        let state = self.contract_listener_set()?;
        state.deliver(&envelope).await?;
        self.record_contract_published(&envelope);
        Ok(())
    }
}

fn invalid_envelope(error: rustok_events::EventContractEnvelopeError) -> Error {
    Error::Validation(error.to_string())
}

/// Local target for a durable delivery adapter. Required module effects are
/// acknowledged by the registered listeners before the adapter may settle.
pub struct AcknowledgedModuleDelivery {
    listeners: EventBus,
}

impl AcknowledgedModuleDelivery {
    pub fn new(listeners: EventBus) -> Result<Self> {
        listeners.ensure_local_listeners_running()?;
        Ok(Self { listeners })
    }
}

#[async_trait::async_trait]
impl EventTransport for AcknowledgedModuleDelivery {
    async fn publish(&self, envelope: EventEnvelope) -> Result<()> {
        self.listeners
            .publish_root_envelope_and_wait(envelope)
            .await
    }

    async fn publish_contract(&self, envelope: ContractEventEnvelope) -> Result<()> {
        let payload = envelope.payload().map_err(invalid_envelope)?;
        if matches!(payload, ContractEventPayload::Root(_))
            || self.listeners.has_contract_handler(&envelope)?
        {
            self.listeners.publish_contract_envelope(envelope).await
        } else if payload.requires_module_delivery() {
            Err(Error::External(
                "required module handler is unavailable".into(),
            ))
        } else {
            Ok(())
        }
    }

    fn reliability_level(&self) -> ReliabilityLevel {
        ReliabilityLevel::InMemory
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

fn poisoned_registry() -> Error {
    Error::External("module listener registry is unavailable; restart the runtime".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use rustok_events::{DomainEvent, EventEnvelope, InventoryReservationEvent};
    use std::sync::atomic::AtomicUsize;
    use tokio::sync::Notify;
    use uuid::Uuid;

    struct Listener {
        calls: Arc<AtomicUsize>,
        failure: bool,
        entered: Option<Arc<Notify>>,
        release: Option<Arc<Notify>>,
    }

    #[async_trait]
    impl EventHandler for Listener {
        fn name(&self) -> &'static str {
            "contract_delivery_regression"
        }
        fn handles(&self, _event: &DomainEvent) -> bool {
            false
        }
        async fn handle(&self, _envelope: &EventEnvelope) -> Result<()> {
            Err(Error::Validation(
                "bounded facts must not enter root handlers".to_owned(),
            ))
        }
        fn handles_contract(&self, payload: &ContractEventPayload) -> bool {
            matches!(payload, ContractEventPayload::InventoryReservation(_))
        }
        async fn handle_contract(&self, _envelope: &ContractEventEnvelope) -> Result<()> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if let Some(entered) = &self.entered {
                entered.notify_one();
            }
            if let Some(release) = &self.release {
                release.notified().await;
            }
            if self.failure {
                return Err(Error::External("projection failed".to_owned()));
            }
            Ok(())
        }
    }

    fn envelope() -> ContractEventEnvelope {
        ContractEventEnvelope::new(
            Uuid::new_v4(),
            Some(Uuid::new_v4()),
            InventoryReservationEvent::Changed {
                product_id: Uuid::new_v4(),
                variant_id: Uuid::new_v4(),
            },
        )
        .unwrap()
    }

    fn listener(calls: &Arc<AtomicUsize>, failure: bool) -> Arc<dyn EventHandler> {
        Arc::new(Listener {
            calls: Arc::clone(calls),
            failure,
            entered: None,
            release: None,
        })
    }

    fn config(max_concurrent: usize) -> DispatcherConfig {
        DispatcherConfig {
            max_concurrent,
            ..DispatcherConfig::default()
        }
    }

    fn root_envelope() -> EventEnvelope {
        EventEnvelope::new(
            Uuid::new_v4(),
            None,
            DomainEvent::TenantUpdated {
                tenant_id: Uuid::new_v4(),
            },
        )
    }

    struct RootListener {
        calls: Arc<AtomicUsize>,
        failure: bool,
        entered: Option<Arc<Notify>>,
        release: Option<Arc<Notify>>,
    }

    #[async_trait]
    impl EventHandler for RootListener {
        fn name(&self) -> &'static str {
            "root_delivery_regression"
        }

        fn handles(&self, event: &DomainEvent) -> bool {
            matches!(event, DomainEvent::TenantUpdated { .. })
        }

        async fn handle(&self, _envelope: &EventEnvelope) -> Result<()> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if let Some(entered) = &self.entered {
                entered.notify_one();
            }
            if let Some(release) = &self.release {
                release.notified().await;
            }
            if self.failure {
                return Err(Error::External("root projection failed".to_owned()));
            }
            Ok(())
        }
    }

    #[tokio::test]
    async fn acknowledged_root_delivery_waits_for_handlers_and_propagates_failure() {
        let bus = EventBus::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let _binding = bus
            .bind_contract_listeners(
                vec![Arc::new(RootListener {
                    calls: Arc::clone(&calls),
                    failure: false,
                    entered: Some(entered.clone()),
                    release: Some(release.clone()),
                })],
                config(1),
            )
            .unwrap();

        let envelope = root_envelope();
        let task = tokio::spawn({
            let bus = bus.clone();
            let envelope = envelope.clone();
            async move { bus.publish_root_envelope_and_wait(envelope).await }
        });
        entered.notified().await;
        assert!(!task.is_finished(), "root delivery must await its handler");
        release.notify_one();
        task.await.unwrap().unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(bus.stats().events_published(), 1);

        let failing_bus = EventBus::new();
        let failing_calls = Arc::new(AtomicUsize::new(0));
        let _failing_binding = failing_bus
            .bind_contract_listeners(
                vec![Arc::new(RootListener {
                    calls: Arc::clone(&failing_calls),
                    failure: true,
                    entered: None,
                    release: None,
                })],
                config(1),
            )
            .unwrap();
        assert!(
            failing_bus
                .publish_root_envelope_and_wait(root_envelope())
                .await
                .is_err(),
            "a failed root projection must keep the outbox event retryable"
        );
        assert_eq!(failing_calls.load(Ordering::SeqCst), 1);
        assert_eq!(failing_bus.stats().events_published(), 0);
    }

    #[tokio::test]
    async fn acknowledged_root_delivery_accepts_an_explicit_empty_registry() {
        let bus = EventBus::new();
        let _binding = bus.bind_contract_listeners(vec![], config(1)).unwrap();
        bus.publish_root_envelope_and_wait(root_envelope())
            .await
            .expect("an initialized empty registry accepts an unhandled root event");
        assert_eq!(bus.stats().events_published(), 1);
    }

    #[tokio::test]
    async fn unbound_and_unmatched_sealed_delivery_are_not_success() {
        let bus = EventBus::new();
        // Invalid configuration refuses before acquiring/poisoning the registry lock.
        assert!(matches!(
            bus.bind_contract_listeners(vec![], config(usize::MAX)),
            Err(Error::Validation(_))
        ));
        let oversized_queue = super::super::DispatcherConfig {
            max_queue_depth: usize::MAX,
            ..Default::default()
        };
        assert!(matches!(
            super::super::EventDispatcher::with_config(bus.clone(), oversized_queue)
                .start_with_contract_delivery(),
            Err(Error::Validation(_))
        ));
        assert!(bus.publish_contract_envelope(envelope()).await.is_err());
        let _binding = bus.bind_contract_listeners(vec![], config(1)).unwrap();
        assert!(!bus.has_contract_handler(&envelope()).unwrap());
        assert!(bus.publish_contract_envelope(envelope()).await.is_err());
    }

    #[tokio::test]
    async fn sealed_delivery_waits_for_handler_completion_and_preserves_root_isolation() {
        let bus = EventBus::new();
        let mut root = bus.subscribe();
        let calls = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let _binding = bus
            .bind_contract_listeners(
                vec![Arc::new(Listener {
                    calls: Arc::clone(&calls),
                    failure: false,
                    entered: Some(entered.clone()),
                    release: Some(release.clone()),
                })],
                config(1),
            )
            .unwrap();
        let task = tokio::spawn({
            let bus = bus.clone();
            async move { bus.publish_contract_envelope(envelope()).await }
        });
        entered.notified().await;
        assert!(!task.is_finished());
        assert!(root.try_recv().is_err());
        release.notify_one();
        task.await.unwrap().unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(bus.stats().events_published(), 1);
    }

    struct PanicListener {
        predicate: bool,
        on_error: bool,
        calls: Arc<std::sync::Mutex<Vec<Uuid>>>,
        panic_next: AtomicBool,
    }

    #[async_trait]
    impl EventHandler for PanicListener {
        fn name(&self) -> &'static str {
            "acknowledged_panic_regression"
        }

        fn handles(&self, _: &DomainEvent) -> bool {
            assert!(!self.predicate, "private predicate panic");
            true
        }

        fn handles_contract(&self, _: &ContractEventPayload) -> bool {
            assert!(!self.predicate, "private predicate panic");
            true
        }

        async fn handle(&self, envelope: &EventEnvelope) -> Result<()> {
            self.calls.lock().unwrap().push(envelope.id);
            if self.on_error {
                return Err(Error::External("projection error".to_owned()));
            }
            assert!(
                !self.panic_next.swap(false, Ordering::SeqCst),
                "private handler panic"
            );
            Ok(())
        }

        async fn on_error(&self, _: &EventEnvelope, _: &Error) {
            panic!("private error callback panic");
        }

        async fn handle_contract(&self, envelope: &ContractEventEnvelope) -> Result<()> {
            self.calls.lock().unwrap().push(envelope.id());
            assert!(
                !self.panic_next.swap(false, Ordering::SeqCst),
                "private handler panic"
            );
            Ok(())
        }
    }

    #[tokio::test]
    async fn acknowledged_panic_refuses_ack_and_replays_original_identity() {
        for (root, fail_fast) in [(true, false), (true, true), (false, false)] {
            let bus = EventBus::new();
            let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
            let _binding = bus
                .bind_contract_listeners(
                    vec![Arc::new(PanicListener {
                        predicate: false,
                        on_error: false,
                        calls: calls.clone(),
                        panic_next: AtomicBool::new(true),
                    })],
                    DispatcherConfig {
                        fail_fast,
                        retry_count: 2,
                        ..config(1)
                    },
                )
                .unwrap();
            let root_event = root_envelope();
            let sealed_event = envelope();
            let id = if root {
                root_event.id
            } else {
                sealed_event.id()
            };
            for expected_success in [false, true] {
                let result = if root {
                    bus.publish_root_envelope_and_wait(root_event.clone()).await
                } else {
                    bus.publish_contract_envelope(sealed_event.clone()).await
                };
                if expected_success {
                    result.unwrap();
                } else {
                    let error = result.unwrap_err().to_string();
                    assert!(error.contains("callback panicked"));
                    assert!(!error.contains("private handler panic"));
                    assert_eq!(bus.stats().events_published(), 0);
                    assert_eq!(
                        *calls.lock().unwrap(),
                        vec![id],
                        "panic must not retry inline"
                    );
                }
            }
            assert_eq!(*calls.lock().unwrap(), vec![id, id]);
            assert_eq!(bus.stats().events_published(), 1);
        }
    }

    #[tokio::test]
    async fn predicate_panic_refuses_preflight_and_delivery_before_any_handler_runs() {
        let bus = EventBus::new();
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let _binding = bus
            .bind_contract_listeners(
                [false, true]
                    .into_iter()
                    .map(|predicate| {
                        Arc::new(PanicListener {
                            predicate,
                            on_error: false,
                            calls: calls.clone(),
                            panic_next: AtomicBool::new(false),
                        }) as Arc<dyn EventHandler>
                    })
                    .collect(),
                config(2),
            )
            .unwrap();
        let sealed = envelope();
        assert!(
            bus.has_contract_handler(&sealed).is_err(),
            "a later predicate panic must not be hidden by an earlier match"
        );
        assert!(bus.publish_contract_envelope(sealed).await.is_err());
        assert!(
            bus.publish_root_envelope_and_wait(root_envelope())
                .await
                .is_err()
        );
        assert!(calls.lock().unwrap().is_empty());
        assert_eq!(bus.stats().events_published(), 0);
    }

    #[tokio::test]
    async fn acknowledged_root_error_callback_panic_is_a_refusal() {
        for fail_fast in [false, true] {
            let bus = EventBus::new();
            let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
            let _binding = bus
                .bind_contract_listeners(
                    vec![Arc::new(PanicListener {
                        predicate: false,
                        on_error: true,
                        calls: calls.clone(),
                        panic_next: AtomicBool::new(false),
                    })],
                    DispatcherConfig {
                        fail_fast,
                        ..config(1)
                    },
                )
                .unwrap();
            let event = root_envelope();
            let error = bus
                .publish_root_envelope_and_wait(event.clone())
                .await
                .unwrap_err();
            assert!(error.to_string().contains("root_handler_panic"));
            assert_eq!(*calls.lock().unwrap(), vec![event.id]);
            assert_eq!(bus.stats().events_published(), 0);
        }
    }

    #[tokio::test]
    async fn concurrent_root_panic_waits_for_peer_before_returning_refusal() {
        let bus = EventBus::new();
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let peer_calls = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let _binding = bus
            .bind_contract_listeners(
                vec![
                    Arc::new(PanicListener {
                        predicate: false,
                        on_error: false,
                        calls: calls.clone(),
                        panic_next: AtomicBool::new(true),
                    }),
                    Arc::new(RootListener {
                        calls: peer_calls.clone(),
                        failure: false,
                        entered: Some(entered.clone()),
                        release: Some(release.clone()),
                    }),
                ],
                config(2),
            )
            .unwrap();
        let event = root_envelope();
        let id = event.id;
        let mut delivery = tokio::spawn({
            let bus = bus.clone();
            async move { bus.publish_root_envelope_and_wait(event).await }
        });
        tokio::time::timeout(std::time::Duration::from_secs(2), entered.notified())
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while calls.lock().unwrap().is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), &mut delivery)
                .await
                .is_err()
        );
        release.notify_one();
        assert!(delivery.await.unwrap().is_err());
        assert_eq!(*calls.lock().unwrap(), vec![id]);
        assert_eq!(peer_calls.load(Ordering::SeqCst), 1);
        assert_eq!(bus.stats().events_published(), 0);
    }

    #[tokio::test]
    async fn handler_failure_propagates_without_acknowledging_or_changing_envelope_identity() {
        let bus = EventBus::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let _binding = bus
            .bind_contract_listeners(vec![listener(&calls, true)], config(1))
            .unwrap();
        let envelope = envelope();
        for _ in 0..2 {
            assert!(
                bus.publish_contract_envelope(envelope.clone())
                    .await
                    .is_err()
            );
        }
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(bus.stats().events_published(), 0);
    }

    #[tokio::test]
    async fn closing_listener_binding_refuses_delivery_and_allows_explicit_rebind() {
        let bus = EventBus::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let binding = bus
            .bind_contract_listeners(vec![listener(&calls, false)], config(1))
            .unwrap();
        assert!(bus.bind_contract_listeners(vec![], config(1)).is_err());
        binding.state.close();
        assert!(bus.has_contract_handler(&envelope()).is_err());
        assert!(bus.publish_contract_envelope(envelope()).await.is_err());
        let _replacement = bus
            .bind_contract_listeners(vec![listener(&calls, false)], config(1))
            .unwrap();
        drop(binding);
        bus.publish_contract_envelope(envelope()).await.unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn bounded_capacity_refuses_instead_of_queuing_another_fact() {
        let bus = EventBus::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let _binding = bus
            .bind_contract_listeners(
                vec![Arc::new(Listener {
                    calls,
                    failure: false,
                    entered: Some(entered.clone()),
                    release: Some(release.clone()),
                })],
                config(1),
            )
            .unwrap();
        let task = tokio::spawn({
            let bus = bus.clone();
            async move { bus.publish_contract_envelope(envelope()).await }
        });
        entered.notified().await;
        assert!(bus.publish_contract_envelope(envelope()).await.is_err());
        release.notify_one();
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn dispatcher_stop_refuses_new_contract_delivery_before_join() {
        let bus = EventBus::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut dispatcher = super::super::EventDispatcher::new(bus.clone());
        dispatcher.register_boxed(listener(&calls, false));
        let running = dispatcher.start_with_contract_delivery().unwrap();
        bus.publish_contract_envelope(envelope()).await.unwrap();
        running.request_stop();
        assert!(bus.publish_contract_envelope(envelope()).await.is_err());
        running.join().await.unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn dispatcher_join_waits_for_admitted_root_and_sealed_delivery() {
        use std::time::Duration;

        // Both root modes and sealed delivery execute outside the broadcast
        // dispatcher's own JoinSet.
        for (root, fail_fast) in [(true, false), (true, true), (false, false)] {
            let bus = EventBus::new();
            let calls = Arc::new(AtomicUsize::new(0));
            let entered = Arc::new(Notify::new());
            let release = Arc::new(Notify::new());
            let mut dispatcher = EventDispatcher::with_config(
                bus.clone(),
                DispatcherConfig {
                    fail_fast,
                    ..config(1)
                },
            );
            if root {
                dispatcher.register(RootListener {
                    calls: calls.clone(),
                    failure: false,
                    entered: Some(entered.clone()),
                    release: Some(release.clone()),
                });
            } else {
                dispatcher.register(Listener {
                    calls: calls.clone(),
                    failure: false,
                    entered: Some(entered.clone()),
                    release: Some(release.clone()),
                });
            }
            let running = dispatcher.start_with_contract_delivery().unwrap();
            let publisher = tokio::spawn({
                let bus = bus.clone();
                async move {
                    if root {
                        bus.publish_root_envelope_and_wait(root_envelope()).await
                    } else {
                        bus.publish_contract_envelope(envelope()).await
                    }
                }
            });
            tokio::time::timeout(Duration::from_secs(2), entered.notified())
                .await
                .expect("handler admitted");
            running.request_stop();
            assert!(
                bus.publish_root_envelope_and_wait(root_envelope())
                    .await
                    .is_err()
            );
            assert!(bus.publish_contract_envelope(envelope()).await.is_err());
            assert!(
                bus.bind_contract_listeners(vec![], config(1)).is_err(),
                "replacement must not overlap a closed but draining registry"
            );

            let mut join = Box::pin(running.join());
            assert!(
                tokio::time::timeout(Duration::from_millis(20), join.as_mut())
                    .await
                    .is_err(),
                "dispatcher must not finish before admitted direct handler"
            );
            release.notify_one();
            assert!(
                tokio::time::timeout(Duration::from_secs(2), publisher)
                    .await
                    .expect("publisher exits")
                    .expect("publisher joins")
                    .is_err(),
                "shutdown-raced delivery must remain retryable"
            );
            tokio::time::timeout(Duration::from_secs(2), join)
                .await
                .expect("dispatcher drains")
                .expect("dispatcher joins");
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            assert_eq!(bus.stats().events_published(), 0);
            let _replacement = bus.bind_contract_listeners(vec![], config(1)).unwrap();
        }
    }

    #[tokio::test]
    async fn dispatcher_abort_closes_contract_delivery_not_only_root_receiver() {
        let bus = EventBus::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut dispatcher = super::super::EventDispatcher::new(bus.clone());
        dispatcher.register_boxed(listener(&calls, false));
        let running = dispatcher.start_with_contract_delivery().unwrap();
        bus.publish_contract_envelope(envelope()).await.unwrap();
        running.abort();
        assert!(bus.publish_contract_envelope(envelope()).await.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}
