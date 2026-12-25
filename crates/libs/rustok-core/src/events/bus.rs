use std::sync::{
    Arc, Mutex, RwLock,
    atomic::{AtomicUsize, Ordering},
};

use tokio::sync::broadcast;
use uuid::Uuid;

use super::backpressure::{BackpressureController, BackpressureOwnership};
use super::contract_delivery::ContractListenerRegistry;
use super::{DomainEvent, EventEnvelope};

const DEFAULT_CHANNEL_CAPACITY: usize = 128;

#[derive(Debug)]
pub struct EventBus {
    pub(super) contract_listeners: ContractListenerRegistry,
    sender: broadcast::Sender<EventEnvelope>,
    stats: Arc<EventBusStats>,
    backpressure: Option<Arc<BackpressureController>>,
    primary_admission: Option<Arc<Mutex<bool>>>,
}

/// Exclusive outbound subscription. Unlike a broadcast observer, this
/// receiver owns admission to the bus and accounts for its unread tail.
pub struct PrimaryEventReceiver {
    receiver: broadcast::Receiver<EventEnvelope>,
    ownership: Arc<BackpressureOwnership>,
    admission: Arc<Mutex<bool>>,
}

impl PrimaryEventReceiver {
    pub fn ownership(&self) -> Arc<BackpressureOwnership> {
        Arc::clone(&self.ownership)
    }

    pub fn close_admission(&self) {
        *self
            .admission
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = false;
    }

    pub fn unread_len(&self) -> usize {
        self.receiver.len()
    }

    pub async fn recv(&mut self) -> Result<EventEnvelope, broadcast::error::RecvError> {
        self.receiver.recv().await
    }

    pub fn try_recv(&mut self) -> Result<EventEnvelope, broadcast::error::TryRecvError> {
        self.receiver.try_recv()
    }
}

impl Drop for PrimaryEventReceiver {
    fn drop(&mut self) {
        // No send may enter between this closure and the unread snapshot.
        // The owner token remains live until receiver and in-flight slots drop.
        self.close_admission();
        self.ownership.release_slots(self.receiver.len());
    }
}

#[derive(Debug, Default)]
pub struct EventBusStats {
    events_published: AtomicUsize,
    events_dropped: AtomicUsize,
    subscribers: AtomicUsize,
}

impl EventBusStats {
    pub fn events_published(&self) -> usize {
        self.events_published.load(Ordering::Relaxed)
    }

    pub fn events_dropped(&self) -> usize {
        self.events_dropped.load(Ordering::Relaxed)
    }

    pub fn subscribers(&self) -> usize {
        self.subscribers.load(Ordering::Relaxed)
    }
}

impl EventBus {
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_CHANNEL_CAPACITY)
    }

    pub fn with_capacity(capacity: usize) -> Self {
        let (sender, _) = broadcast::channel(capacity);
        Self {
            contract_listeners: Arc::new(RwLock::new(None)),
            sender,
            stats: Arc::new(EventBusStats::default()),
            backpressure: None,
            primary_admission: None,
        }
    }

    /// Creates an EventBus with backpressure control enabled
    pub fn with_backpressure(capacity: usize, backpressure: BackpressureController) -> Self {
        let (sender, _) = broadcast::channel(capacity);
        Self {
            contract_listeners: Arc::new(RwLock::new(None)),
            sender,
            stats: Arc::new(EventBusStats::default()),
            backpressure: Some(Arc::new(backpressure)),
            primary_admission: None,
        }
    }

    /// Outbound compatibility bridge: only an installed primary receiver may
    /// admit publications. Raw observers are not a persistence authority.
    pub fn with_required_primary(capacity: usize, backpressure: BackpressureController) -> Self {
        let mut bus = Self::with_backpressure(capacity, backpressure);
        bus.primary_admission = Some(Arc::new(Mutex::new(false)));
        bus
    }

    /// Install the receiver and its exclusive claim before opening admission.
    /// No historical reservations may be assigned to a late subscription.
    pub fn subscribe_primary(&self) -> crate::Result<PrimaryEventReceiver> {
        let admission = self.primary_admission.as_ref().ok_or_else(|| {
            crate::Error::External("event bus does not require primary admission".to_owned())
        })?;
        let mut active = admission
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *active {
            return Err(crate::Error::External(
                "primary event receiver already active".to_owned(),
            ));
        }
        let ownership = self
            .backpressure
            .as_ref()
            .and_then(|controller| controller.claim_primary_ownership())
            .ok_or_else(|| {
                crate::Error::External("previous event receiver still owns slots".to_owned())
            })?;
        let receiver = self.subscribe();
        *active = true;
        Ok(PrimaryEventReceiver {
            receiver,
            ownership: Arc::new(ownership),
            admission: Arc::clone(admission),
        })
    }

    pub(super) fn record_contract_published(
        &self,
        envelope: &rustok_events::ContractEventEnvelope,
    ) {
        self.stats.events_published.fetch_add(1, Ordering::Relaxed);
        rustok_telemetry::metrics::record_event_published(
            envelope.event_type(),
            &envelope.tenant_id().to_string(),
        );
    }

    pub(super) fn record_root_published(&self, envelope: &EventEnvelope) {
        self.stats.events_published.fetch_add(1, Ordering::Relaxed);
        rustok_telemetry::metrics::record_event_published(
            &envelope.event_type,
            &envelope.tenant_id.to_string(),
        );
    }

    pub fn stats(&self) -> Arc<EventBusStats> {
        Arc::clone(&self.stats)
    }

    /// Returns the backpressure controller if enabled
    pub fn backpressure(&self) -> Option<Arc<BackpressureController>> {
        self.backpressure.as_ref().map(Arc::clone)
    }

    /// Claims fallback release ownership of this bus's backpressure slots.
    ///
    /// Exactly one consumer may release slots per bus (see
    /// [`super::BackpressureOwnership`]); in-memory dispatchers use this when
    /// no durable gate owns the bus.
    pub fn claim_backpressure_ownership(&self) -> Option<super::BackpressureOwnership> {
        if self.primary_admission.is_some() {
            return None;
        }
        self.backpressure
            .as_ref()
            .and_then(|controller| controller.claim_ownership())
    }

    /// Claims primary release ownership, preempting a fallback owner. The
    /// durable event forwarder uses this: slots are released only after the
    /// event is persisted, regardless of consumer startup order.
    pub fn claim_primary_backpressure_ownership(&self) -> Option<super::BackpressureOwnership> {
        if self.primary_admission.is_some() {
            return None;
        }
        self.backpressure
            .as_ref()
            .and_then(|controller| controller.claim_primary_ownership())
    }

    pub fn subscribe(&self) -> broadcast::Receiver<EventEnvelope> {
        let receiver = self.sender.subscribe();
        self.stats
            .subscribers
            .store(self.sender.receiver_count(), Ordering::Relaxed);
        receiver
    }

    #[tracing::instrument(
        name = "eventbus.publish",
        skip(self, event),
        fields(
            event.type = %event.event_type(),
            tenant_id = %tenant_id,
            actor_id = tracing::field::Empty,
            event.id = tracing::field::Empty,
            otel.kind = "producer"
        )
    )]
    pub fn publish(
        &self,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        event: DomainEvent,
    ) -> crate::Result<()> {
        let span = tracing::Span::current();

        if let Some(actor_id) = actor_id {
            span.record("actor_id", tracing::field::display(actor_id));
        }

        let envelope = EventEnvelope::new(tenant_id, actor_id, event);
        span.record("event.id", tracing::field::display(envelope.id));

        self.publish_envelope(envelope)
    }

    #[tracing::instrument(
        name = "eventbus.publish_envelope",
        skip(self, envelope),
        fields(
            event.type = %envelope.event.event_type(),
            event.id = %envelope.id,
            tenant_id = %envelope.tenant_id,
            backpressure.enabled = self.backpressure.is_some(),
            receiver_count = self.sender.receiver_count(),
            otel.kind = "producer"
        )
    )]
    pub fn publish_envelope(&self, envelope: EventEnvelope) -> crate::Result<()> {
        envelope
            .validate_registered_schema()
            .map_err(|error| crate::Error::Validation(error.to_string()))?;

        // Check backpressure if enabled
        if let Some(backpressure) = &self.backpressure
            && let Err(e) = backpressure.try_acquire()
        {
            tracing::warn!(
                error = %e,
                event_type = envelope.event.event_type(),
                "Event rejected due to backpressure"
            );
            self.stats.events_dropped.fetch_add(1, Ordering::Relaxed);
            return Err(crate::Error::External(format!(
                "Event rejected due to backpressure: {}",
                e
            )));
        }

        // Keep the subscriber gauge honest on the publish path as well:
        // receivers can drop without a matching subscribe() call.
        self.stats
            .subscribers
            .store(self.sender.receiver_count(), Ordering::Relaxed);

        if self.sender.receiver_count() == 0 {
            tracing::debug!(
                event_type = envelope.event.event_type(),
                "Event publication has no subscribers"
            );
        }

        let published_event_type = envelope.event_type.clone();
        let published_tenant_id = envelope.tenant_id;

        // Only the synchronous send is fenced. Admission reservation and
        // telemetry stay outside the mutex; a refused send rolls back its own
        // reservation even if a successor subscribes in the meantime.
        let sent = if let Some(admission) = &self.primary_admission {
            let active = admission
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if *active {
                Some(self.sender.send(envelope))
            } else {
                None
            }
        } else {
            Some(self.sender.send(envelope))
        };
        let Some(sent) = sent else {
            if let Some(backpressure) = &self.backpressure {
                backpressure.release();
            }
            self.stats.events_dropped.fetch_add(1, Ordering::Relaxed);
            return Err(crate::Error::External(
                "primary event receiver is not admitting publications".to_owned(),
            ));
        };

        match sent {
            Ok(_) => {
                self.stats.events_published.fetch_add(1, Ordering::Relaxed);
                rustok_telemetry::metrics::record_event_published(
                    &published_event_type,
                    &published_tenant_id.to_string(),
                );
                tracing::debug!("Event published successfully");
                Ok(())
            }
            Err(error) => {
                // Release backpressure slot on send failure
                if let Some(backpressure) = &self.backpressure {
                    backpressure.release();
                }
                self.stats.events_dropped.fetch_add(1, Ordering::Relaxed);
                let dropped_count = self.stats.events_dropped.load(Ordering::Relaxed);
                tracing::error!(
                    event_type = error.0.event.event_type(),
                    dropped_count,
                    "Event dropped - no receivers. CQRS indexes may become inconsistent!"
                );
                Err(crate::Error::External(format!(
                    "Event dropped (no receivers): {}. Total dropped: {}",
                    error.0.event.event_type(),
                    dropped_count,
                )))
            }
        }
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for EventBus {
    fn clone(&self) -> Self {
        Self {
            contract_listeners: Arc::clone(&self.contract_listeners),
            sender: self.sender.clone(),
            stats: Arc::clone(&self.stats),
            backpressure: self.backpressure.as_ref().map(Arc::clone),
            primary_admission: self.primary_admission.as_ref().map(Arc::clone),
        }
    }
}
