//! Event bus testing utilities
//!
//! Provides a mock event bus for testing event publishing and handling.

use rustok_core::events::{TransactionalEventBus, check_event_dispatch};
use rustok_core::{EventBus, EventTransport, ReliabilityLevel};
use rustok_events::{ContractEventEnvelope, DomainEvent, EventEnvelope};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::{any::Any, fmt};
use uuid::Uuid;

/// In-memory event sink. A shared clone sees the same recordings; a new
/// transport has its own empty recorder. Acceptance is not durable commit or
/// subscriber delivery, including when used through a test transaction fallback.
/// Both envelope kinds must pass their canonical registered-schema validation
/// and any active task-local dispatch fence before recording. Cancellation
/// while a fence is pending leaves no record.
/// Debug exposes only counts, never recorded envelopes or identities.
#[derive(Clone, Default)]
pub struct MockEventTransport {
    records: Arc<Mutex<TransportRecords>>,
}

#[derive(Default)]
struct TransportRecords {
    domain: Vec<EventEnvelope>,
    contract: Vec<ContractEventEnvelope>,
}

impl fmt::Debug for MockEventTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Diagnostics must not wait on the recorder (including when a
        // caller formats a fixture during unwinding). Release the guard
        // before formatting and do not recover potentially poisoned data.
        let counts = self
            .records
            .try_lock()
            .ok()
            .map(|records| (records.domain.len(), records.contract.len()));
        let mut debug = f.debug_struct("MockEventTransport");
        if let Some((domain, contract)) = counts {
            debug
                .field("domain_count", &domain)
                .field("contract_count", &contract);
        } else {
            debug.field("records", &"unavailable");
        }
        debug.finish()
    }
}

#[async_trait::async_trait]
impl EventTransport for MockEventTransport {
    async fn publish(&self, envelope: EventEnvelope) -> rustok_core::Result<()> {
        envelope.validate_registered_schema().map_err(|_| {
            rustok_core::Error::Validation(
                "mock domain envelope failed registered schema validation".into(),
            )
        })?;
        check_event_dispatch(&envelope.id.to_string()).await?;
        self.records.lock().unwrap().domain.push(envelope);
        Ok(())
    }

    async fn publish_contract(&self, envelope: ContractEventEnvelope) -> rustok_core::Result<()> {
        envelope.validate_registered_schema().map_err(|_| {
            rustok_core::Error::Validation(
                "mock contract envelope failed registered schema validation".into(),
            )
        })?;
        check_event_dispatch(&envelope.id().to_string()).await?;
        self.records.lock().unwrap().contract.push(envelope);
        Ok(())
    }

    fn reliability_level(&self) -> ReliabilityLevel {
        // Recording in memory is not a durable delivery or transaction capability.
        ReliabilityLevel::InMemory
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl MockEventTransport {
    pub fn new() -> Self {
        Self::default()
    }

    /// Total accepted domain and contract envelopes in this recorder.
    pub fn event_count(&self) -> usize {
        let records = self.records.lock().unwrap();
        records.domain.len() + records.contract.len()
    }

    /// Complete domain envelopes in recording order, including actor and event ID.
    pub fn recorded_domain_events(&self) -> Vec<EventEnvelope> {
        self.records.lock().unwrap().domain.clone()
    }

    /// Complete contract envelopes in recording order.
    pub fn recorded_contract_events(&self) -> Vec<ContractEventEnvelope> {
        self.records.lock().unwrap().contract.clone()
    }

    /// Matches either a canonical domain name (or its historical fixture alias)
    /// or an exact contract name.
    pub fn has_event_of_type(&self, event_type: &str) -> bool {
        let records = self.records.lock().unwrap();
        records
            .domain
            .iter()
            .any(|e| matches_domain_type(&e.event, event_type))
            || records
                .contract
                .iter()
                .any(|e| e.event_type() == event_type)
    }

    /// Domain payloads only. Use contract_events_of_type for typed contracts.
    pub fn events_of_type(&self, event_type: &str) -> Vec<DomainEvent> {
        self.records
            .lock()
            .unwrap()
            .domain
            .iter()
            .filter(|e| matches_domain_type(&e.event, event_type))
            .map(|e| e.event.clone())
            .collect()
    }

    pub fn contract_events_of_type(&self, event_type: &str) -> Vec<ContractEventEnvelope> {
        self.records
            .lock()
            .unwrap()
            .contract
            .iter()
            .filter(|e| e.event_type() == event_type)
            .cloned()
            .collect()
    }

    pub fn domain_events_for_tenant(&self, tenant_id: Uuid) -> Vec<EventEnvelope> {
        self.records
            .lock()
            .unwrap()
            .domain
            .iter()
            .filter(|e| e.tenant_id == tenant_id)
            .cloned()
            .collect()
    }

    pub fn contract_events_for_tenant(&self, tenant_id: Uuid) -> Vec<ContractEventEnvelope> {
        self.records
            .lock()
            .unwrap()
            .contract
            .iter()
            .filter(|e| e.tenant_id() == tenant_id)
            .cloned()
            .collect()
    }

    pub fn clear(&self) {
        *self.records.lock().unwrap() = TransportRecords::default();
    }

    pub fn is_empty(&self) -> bool {
        self.event_count() == 0
    }
}

/// Creates a new TransactionalEventBus for testing.
///
/// This is a convenience function for creating a TransactionalEventBus
/// that records events without requiring a real database.
/// Unsupported transactional writes always reject, independent of the
/// resolved Cargo feature graph. Explicit non-durable tests must select
/// `mock_non_durable_event_bus` with the test compatibility feature.
/// This strict default and `strict_mock_transactional_event_bus` share
/// the same implementation.
///
/// # Example
///
/// ```rust
/// use rustok_test_utils::mock_transactional_event_bus;
/// use rustok_core::events::TransactionalEventBus;
///
/// let bus: TransactionalEventBus = mock_transactional_event_bus();
/// ```
pub fn mock_transactional_event_bus() -> TransactionalEventBus {
    strict_mock_transactional_event_bus()
}

/// Deliberately non-durable mock publication for a test that selects the
/// compatibility feature. Records can survive a rollback: never use this
/// constructor as proof of transactional persistence or delivery.
#[cfg(feature = "test-transport-fallback")]
pub fn mock_non_durable_event_bus() -> TransactionalEventBus {
    TransactionalEventBus::new_with_test_fallback(Arc::new(MockEventTransport::new()))
}

/// Always rejects unsupported transactional writes, even when Cargo
/// unifies the public utility's or Core's compatibility feature.
/// Use `TransactionalEventBus::new_strict` with a caller-owned
/// `MockEventTransport` when recorded envelopes must remain inspectable.
pub fn strict_mock_transactional_event_bus() -> TransactionalEventBus {
    TransactionalEventBus::new_strict(Arc::new(MockEventTransport::new()))
}

/// A mock event bus that records attempted and accepted publications separately.
///
/// Without a subscriber, the inner bus rejects publication. Attempt counts
/// do not prove acceptance, durable effects or delivery. Clones share both
/// the bus and recorder; construct a new instance for an independent fixture.
/// Debug exposes only attempt and acceptance counts, not the inner bus or data.
///
/// # Example
///
/// ```rust
/// use rustok_test_utils::MockEventBus;
/// use rustok_core::DomainEvent;
/// use uuid::Uuid;
///
/// #[tokio::test]
/// async fn test_event_publishing() {
///     let mock_bus = MockEventBus::new();
///     let tenant_id = Uuid::new_v4();
///     let mut receiver = mock_bus.subscribe();
///
///     // Publish an event
///     mock_bus.publish(tenant_id, None, DomainEvent::NodeCreated {
///         node_id: Uuid::new_v4(),
///         kind: "post".to_string(),
///         author_id: None,
///     }).unwrap();
///
///     // Verify event was recorded
///     assert_eq!(mock_bus.event_count(), 1);
///     assert!(mock_bus.has_event_of_type("NodeCreated"));
///     assert_eq!(mock_bus.accepted_envelopes().len(), 1);
///     assert_eq!(receiver.recv().await.unwrap().tenant_id, tenant_id);
/// }
/// ```
#[derive(Clone)]
pub struct MockEventBus {
    inner: EventBus,
    records: Arc<Mutex<BusRecords>>,
}

#[derive(Default)]
struct BusRecords {
    attempted: Vec<Arc<BusAttempt>>,
}

struct BusAttempt {
    envelope: EventEnvelope,
    accepted: AtomicBool,
}

impl BusAttempt {
    fn is_accepted(&self) -> bool {
        self.accepted.load(Ordering::Acquire)
    }
}

impl fmt::Debug for MockEventBus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let counts = self.records.try_lock().ok().map(|records| {
            (
                records.attempted.len(),
                records
                    .attempted
                    .iter()
                    .filter(|attempt| attempt.is_accepted())
                    .count(),
            )
        });
        let mut debug = f.debug_struct("MockEventBus");
        if let Some((attempted, accepted)) = counts {
            debug
                .field("attempted_count", &attempted)
                .field("accepted_count", &accepted);
        } else {
            debug.field("records", &"unavailable");
        }
        debug.finish()
    }
}

impl MockEventBus {
    /// Creates a new mock event bus.
    pub fn new() -> Self {
        Self {
            inner: EventBus::new(),
            records: Arc::new(Mutex::new(BusRecords::default())),
        }
    }

    /// Creates a new mock event bus with a specific channel capacity.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            inner: EventBus::with_capacity(capacity),
            records: Arc::new(Mutex::new(BusRecords::default())),
        }
    }

    /// Subscribe to the real in-memory bus. Receipt is a separate assertion
    /// from successful publication.
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<EventEnvelope> {
        self.inner.subscribe()
    }

    /// Records an attempt, then records acceptance only on a successful send.
    /// Snapshots preserve attempt admission order, not concurrent wire order.
    /// Join publishers before asserting final acceptance; use the subscriber
    /// to assert receipt order.
    pub fn publish(
        &self,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        event: DomainEvent,
    ) -> rustok_core::Result<()> {
        let attempt = Arc::new(BusAttempt {
            envelope: EventEnvelope::new(tenant_id, actor_id, event),
            accepted: AtomicBool::new(false),
        });
        self.records
            .lock()
            .unwrap()
            .attempted
            .push(Arc::clone(&attempt));
        // Core publication invokes synchronous tracing and metrics callbacks.
        // Never hold the recorder lock across that boundary. The acceptance
        // flag belongs to this exact attempt, so a concurrent clear cannot
        // resurrect it in the next recorder generation.
        self.inner.publish_envelope(attempt.envelope.clone())?;
        // Serialize acceptance with snapshots and clear. The attempt is
        // independently owned, so it may already be absent from the ledger.
        let _records = self.records.lock().unwrap();
        attempt.accepted.store(true, Ordering::Release);
        Ok(())
    }

    /// Historical count: attempts, including rejected publications.
    pub fn event_count(&self) -> usize {
        self.records.lock().unwrap().attempted.len()
    }

    pub fn attempted_envelopes(&self) -> Vec<EventEnvelope> {
        self.records
            .lock()
            .unwrap()
            .attempted
            .iter()
            .map(|attempt| attempt.envelope.clone())
            .collect()
    }

    pub fn accepted_envelopes(&self) -> Vec<EventEnvelope> {
        self.records
            .lock()
            .unwrap()
            .attempted
            .iter()
            .filter(|attempt| attempt.is_accepted())
            .map(|attempt| attempt.envelope.clone())
            .collect()
    }

    /// Matches attempts, including rejected publications.
    pub fn has_event_of_type(&self, event_type: &str) -> bool {
        self.records
            .lock()
            .unwrap()
            .attempted
            .iter()
            .any(|e| matches_domain_type(&e.envelope.event, event_type))
    }

    /// Returns attempted payloads of a specific domain type.
    pub fn events_of_type(&self, event_type: &str) -> Vec<DomainEvent> {
        self.records
            .lock()
            .unwrap()
            .attempted
            .iter()
            .filter(|e| matches_domain_type(&e.envelope.event, event_type))
            .map(|e| e.envelope.event.clone())
            .collect()
    }

    /// Returns attempted payloads for a specific tenant.
    pub fn events_for_tenant(&self, tenant_id: Uuid) -> Vec<DomainEvent> {
        self.records
            .lock()
            .unwrap()
            .attempted
            .iter()
            .filter(|e| e.envelope.tenant_id == tenant_id)
            .map(|e| e.envelope.event.clone())
            .collect()
    }

    /// Clears all admitted attempts, including pending ones, but not queued
    /// subscriber messages. Finishing an old send cannot add it back.
    pub fn clear(&self) {
        *self.records.lock().unwrap() = BusRecords::default();
    }

    pub fn is_empty(&self) -> bool {
        self.event_count() == 0
    }

    /// Returns all attempted payloads.
    pub fn all_events(&self) -> Vec<DomainEvent> {
        self.records
            .lock()
            .unwrap()
            .attempted
            .iter()
            .map(|e| e.envelope.event.clone())
            .collect()
    }
}

impl Default for MockEventBus {
    fn default() -> Self {
        Self::new()
    }
}

/// Creates a new mock event bus.
///
/// This is a convenience function for creating a MockEventBus.
///
/// # Example
///
/// ```rust
/// use rustok_test_utils::mock_event_bus;
///
/// let bus = mock_event_bus();
/// ```
pub fn mock_event_bus() -> MockEventBus {
    MockEventBus::new()
}

fn matches_domain_type(event: &DomainEvent, event_type: &str) -> bool {
    event.event_type() == event_type
        || event_type_name(event, &['.', '_']) == event_type
        || event_type_name(event, &['.']) == event_type
}

/// Derives aliases from canonical names, never from an owner-specific table.
/// Retain the historical dot-only alias for existing consumers.
fn event_type_name(event: &DomainEvent, separators: &[char]) -> String {
    event
        .event_type()
        .split(separators)
        .map(|segment| {
            let mut chars = segment.chars();
            match chars.next() {
                Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<String>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_does_not_wait_for_busy_or_poisoned_recorders() {
        use std::{sync::mpsc, thread, time::Duration};

        let bus = MockEventBus::new();
        let transport = MockEventTransport::new();
        let bus_guard = bus.records.lock().unwrap();
        let transport_guard = transport.records.lock().unwrap();
        let bus_clone = bus.clone();
        let transport_clone = transport.clone();
        let (sender, receiver) = mpsc::channel();
        let worker = thread::spawn(move || {
            sender
                .send((format!("{bus_clone:?}"), format!("{transport_clone:#?}")))
                .unwrap();
        });
        let result = receiver.recv_timeout(Duration::from_secs(2));
        // Always release and join, even if a regression tries to take
        // a blocking lock.
        drop(bus_guard);
        drop(transport_guard);
        worker.join().unwrap();
        let (bus_debug, transport_debug) = result.expect("Debug must not wait on a recorder");
        for debug in [bus_debug, transport_debug] {
            assert!(debug.contains("unavailable"));
        }

        let bus_clone = bus.clone();
        let transport_clone = transport.clone();
        assert!(
            thread::spawn(move || {
                let _bus = bus_clone.records.lock().unwrap();
                let _transport = transport_clone.records.lock().unwrap();
                panic!("synthetic poison");
            })
            .join()
            .is_err()
        );
        assert!(format!("{bus:?}").contains("unavailable"));
        assert!(format!("{transport:#?}").contains("unavailable"));
    }

    #[test]
    fn test_mock_event_bus() {
        let bus = MockEventBus::new();
        let tenant_id = Uuid::new_v4();

        assert!(bus.is_empty());
        assert_eq!(bus.event_count(), 0);

        assert!(
            bus.publish(
                tenant_id,
                None,
                DomainEvent::NodeCreated {
                    node_id: Uuid::new_v4(),
                    kind: "post".to_string(),
                    author_id: Some(Uuid::new_v4()),
                },
            )
            .is_err()
        );

        assert!(!bus.is_empty());
        assert_eq!(bus.event_count(), 1);
        assert!(bus.has_event_of_type("NodeCreated"));
        assert!(!bus.has_event_of_type("NodeUpdated"));
    }

    #[test]
    fn test_event_filtering() {
        let bus = MockEventBus::new();
        let tenant_id = Uuid::new_v4();

        assert!(
            bus.publish(
                tenant_id,
                None,
                DomainEvent::NodeCreated {
                    node_id: Uuid::new_v4(),
                    kind: "post".to_string(),
                    author_id: Some(Uuid::new_v4()),
                },
            )
            .is_err()
        );

        assert!(
            bus.publish(
                tenant_id,
                None,
                DomainEvent::NodeUpdated {
                    node_id: Uuid::new_v4(),
                    kind: "post".to_string(),
                },
            )
            .is_err()
        );

        assert_eq!(bus.events_of_type("NodeCreated").len(), 1);
        assert_eq!(bus.events_of_type("NodeUpdated").len(), 1);
    }

    #[test]
    fn test_clear_events() {
        let bus = MockEventBus::new();
        let tenant_id = Uuid::new_v4();

        assert!(
            bus.publish(
                tenant_id,
                None,
                DomainEvent::NodeCreated {
                    node_id: Uuid::new_v4(),
                    kind: "post".to_string(),
                    author_id: Some(Uuid::new_v4()),
                },
            )
            .is_err()
        );

        assert_eq!(bus.event_count(), 1);

        bus.clear();

        assert!(bus.is_empty());
        assert_eq!(bus.event_count(), 0);
    }
}
