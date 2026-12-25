//! Event bus testing utilities
//!
//! Provides a mock event bus for testing event publishing and handling.

use rustok_core::events::TransactionalEventBus;
use rustok_core::{EventBus, EventTransport, ReliabilityLevel};
use rustok_events::{ContractEventEnvelope, DomainEvent, EventEnvelope};
use std::any::Any;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

/// In-memory event sink. A shared clone sees the same recordings; a new
/// transport has its own empty recorder. Acceptance is not durable commit or
/// subscriber delivery, including when used through a test transaction fallback.
#[derive(Debug, Clone, Default)]
pub struct MockEventTransport {
    records: Arc<Mutex<TransportRecords>>,
}

#[derive(Debug, Default)]
struct TransportRecords {
    domain: Vec<EventEnvelope>,
    contract: Vec<ContractEventEnvelope>,
}

#[async_trait::async_trait]
impl EventTransport for MockEventTransport {
    async fn publish(&self, envelope: EventEnvelope) -> rustok_core::Result<()> {
        self.records.lock().unwrap().domain.push(envelope);
        Ok(())
    }

    async fn publish_contract(&self, envelope: ContractEventEnvelope) -> rustok_core::Result<()> {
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
/// Unsupported transactional writes are rejected by default. Explicitly
/// enabling the `test-transport-fallback` feature on the resolved Core graph
/// permits non-durable publication via the legacy publish-in-transaction
/// methods, even if the transaction rolls back. This is never commit proof.
/// Strict append/write-once methods still reject the in-memory transport.
/// Cargo features are additive: isolate strict tests from fallback-enabled
/// dependencies.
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
    let transport = Arc::new(MockEventTransport::new());
    TransactionalEventBus::new(transport)
}

/// A mock event bus that records attempted and accepted publications separately.
///
/// Without a subscriber, the inner bus rejects publication. Attempt counts
/// do not prove acceptance, durable effects or delivery. Clones share both
/// the bus and recorder; construct a new instance for an independent fixture.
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
#[derive(Debug, Clone)]
pub struct MockEventBus {
    inner: EventBus,
    records: Arc<Mutex<BusRecords>>,
}

#[derive(Debug, Default)]
struct BusRecords {
    attempted: Vec<EventEnvelope>,
    accepted: Vec<EventEnvelope>,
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
    pub fn publish(
        &self,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        event: DomainEvent,
    ) -> rustok_core::Result<()> {
        let envelope = EventEnvelope::new(tenant_id, actor_id, event);
        let mut records = self.records.lock().unwrap();
        records.attempted.push(envelope.clone());
        self.inner.publish_envelope(envelope.clone())?;
        records.accepted.push(envelope);
        Ok(())
    }

    /// Historical count: attempts, including rejected publications.
    pub fn event_count(&self) -> usize {
        self.records.lock().unwrap().attempted.len()
    }

    pub fn attempted_envelopes(&self) -> Vec<EventEnvelope> {
        self.records.lock().unwrap().attempted.clone()
    }

    pub fn accepted_envelopes(&self) -> Vec<EventEnvelope> {
        self.records.lock().unwrap().accepted.clone()
    }

    /// Matches attempts, including rejected publications.
    pub fn has_event_of_type(&self, event_type: &str) -> bool {
        self.records
            .lock()
            .unwrap()
            .attempted
            .iter()
            .any(|e| matches_domain_type(&e.event, event_type))
    }

    /// Returns attempted payloads of a specific domain type.
    pub fn events_of_type(&self, event_type: &str) -> Vec<DomainEvent> {
        self.records
            .lock()
            .unwrap()
            .attempted
            .iter()
            .filter(|e| matches_domain_type(&e.event, event_type))
            .map(|e| e.event.clone())
            .collect()
    }

    /// Returns attempted payloads for a specific tenant.
    pub fn events_for_tenant(&self, tenant_id: Uuid) -> Vec<DomainEvent> {
        self.records
            .lock()
            .unwrap()
            .attempted
            .iter()
            .filter(|e| e.tenant_id == tenant_id)
            .map(|e| e.event.clone())
            .collect()
    }

    /// Clears the recorder, not queued subscriber messages.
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
            .map(|e| e.event.clone())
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
    event.event_type() == event_type || event_type_name(event) == event_type
}

/// Preserves the historical PascalCase fixture selector.
fn event_type_name(event: &DomainEvent) -> String {
    event
        .event_type()
        .split('.')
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
