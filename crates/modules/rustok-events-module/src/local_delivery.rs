//! Events-owned local acknowledgement target for the SQL delivery route.
use std::any::Any;
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use rustok_core::events::{
    ContractEventEnvelope, EventBus, EventEnvelope, EventTransport, ReliabilityLevel,
};

static EVENT_LOCAL_DELIVERY_FAILURE_TOTAL: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EventLocalDeliveryMetricsSnapshot {
    pub failure_total: u64,
}


pub fn event_local_delivery_metrics_snapshot() -> EventLocalDeliveryMetricsSnapshot {
    EventLocalDeliveryMetricsSnapshot {
        failure_total: EVENT_LOCAL_DELIVERY_FAILURE_TOTAL.load(Ordering::Relaxed),
    }
}

#[derive(Clone)]
pub struct LocalEventDeliveryTransport {
    listeners: EventBus,
}

impl LocalEventDeliveryTransport {
    /// Compose the target before the host binds its dispatcher. Every delivery
    /// still requires an active listener registry at the acknowledgement boundary.
    pub fn new(listeners: EventBus) -> Self {
        Self { listeners }
    }
}

#[async_trait]
impl EventTransport for LocalEventDeliveryTransport {
    async fn publish(&self, envelope: EventEnvelope) -> rustok_core::Result<()> {
        let event_id = envelope.id;
        let event_type = envelope.event.event_type();
        if let Err(error) = self
            .listeners
            .publish_root_envelope_and_wait(envelope)
            .await
        {
            EVENT_LOCAL_DELIVERY_FAILURE_TOTAL.fetch_add(1, Ordering::Relaxed);
            rustok_telemetry::metrics::record_event_error(event_type, "local_delivery");
            tracing::error!(
                event_id = %event_id,
                event_type,
                failure_code = "local_root_event_delivery_failed",
                "Local root-event delivery failed"
            );
            return Err(error);
        }
        Ok(())
    }

    async fn publish_contract(&self, envelope: ContractEventEnvelope) -> rustok_core::Result<()> {
        let event_id = envelope.id();
        let event_type = envelope.event_type().to_owned();
        // A root wrapped in a contract envelope must also await its handlers.
        // MemoryTransport::publish_contract would broadcast that root instead.
        if let Err(error) = self.listeners.publish_contract_envelope(envelope).await {
            EVENT_LOCAL_DELIVERY_FAILURE_TOTAL.fetch_add(1, Ordering::Relaxed);
            rustok_telemetry::metrics::record_event_error(&event_type, "local_contract_delivery");
            tracing::error!(
                %event_id,
                %event_type,
                failure_code = "local_contract_delivery_failed",
                "Local contract delivery failed"
            );
            return Err(error);
        }
        Ok(())
    }

    fn reliability_level(&self) -> ReliabilityLevel {
        ReliabilityLevel::InMemory
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}
