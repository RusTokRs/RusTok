use std::future::Future;
use std::sync::Arc;

use rustok_core::Result;
use rustok_core::events::{EventTransport, ReliabilityLevel};
use rustok_events::{ContractEventEnvelope, EventEnvelope};
use rustok_iggy::{IggyMode, IggyTransport};
use rustok_telemetry::metrics::{OutboxIggyStage, measure_outbox_iggy_stage};
use uuid::Uuid;

use crate::relay::require_broker_only_route;
use crate::{BrokerOnlyRecoveryTransport, publish_primary_with_checkpoint};

/// The producer side of Outbox-to-Iggy delivery. Completion covers broker
/// acceptance and the route's required checkpoint. The relay target decides
/// whether it also has a local delivery obligation.
#[derive(Clone)]
pub struct IggyRelayPublisher {
    broker: Arc<IggyTransport>,
}

impl IggyRelayPublisher {
    pub fn new(broker: Arc<IggyTransport>) -> Self {
        Self { broker }
    }

    pub fn broker(&self) -> &IggyTransport {
        &self.broker
    }

    pub async fn publish_root(&self, envelope: EventEnvelope, local_required: bool) -> Result<()> {
        self.publish(
            envelope.id,
            local_required,
            self.broker.config().mode == IggyMode::External,
            self.broker.publish(envelope),
        )
        .await
    }

    pub async fn publish_contract(
        &self,
        envelope: ContractEventEnvelope,
        local_required: bool,
    ) -> Result<()> {
        self.publish(
            envelope.id(),
            local_required,
            self.broker.config().mode == IggyMode::External,
            self.broker.publish_contract(envelope),
        )
        .await
    }

    async fn publish(
        &self,
        id: Uuid,
        local_required: bool,
        checkpoint_enabled: bool,
        send: impl Future<Output = Result<()>> + Send,
    ) -> Result<()> {
        measure_outbox_iggy_stage(OutboxIggyStage::Primary, async {
            self.broker.verify_admitted_route().await?;
            publish_primary_with_checkpoint(
                id,
                local_required,
                checkpoint_enabled,
                measure_outbox_iggy_stage(OutboxIggyStage::BrokerPublish, send),
            )
            .await
        })
        .await
    }
}

/// Relay target whose delivery completes at confirmed Iggy acceptance.
/// The route name distinguishes this use from other delivery contracts.
pub struct IggyBrokerDelivery {
    publisher: IggyRelayPublisher,
    route: String,
}

impl IggyBrokerDelivery {
    pub fn new(broker: Arc<IggyTransport>, route_name: &str) -> Self {
        let route = format!("{route_name}:{}", broker.admitted_route_fingerprint());
        Self {
            publisher: IggyRelayPublisher::new(broker),
            route,
        }
    }

    pub fn delivery_route(&self) -> &str {
        &self.route
    }

    pub(crate) fn broker(&self) -> &IggyTransport {
        self.publisher.broker()
    }

    pub(crate) fn shared_broker(&self) -> Arc<IggyTransport> {
        self.publisher.broker.clone()
    }
}

#[async_trait::async_trait]
impl EventTransport for IggyBrokerDelivery {
    async fn publish(&self, envelope: EventEnvelope) -> Result<()> {
        require_broker_only_route(&self.route)?;
        self.publisher
            .publish(
                envelope.id,
                false,
                true,
                self.publisher.broker().publish(envelope),
            )
            .await
    }

    async fn publish_contract(&self, envelope: ContractEventEnvelope) -> Result<()> {
        require_broker_only_route(&self.route)?;
        self.publisher
            .publish(
                envelope.id(),
                false,
                true,
                self.publisher.broker().publish_contract(envelope),
            )
            .await
    }

    fn reliability_level(&self) -> ReliabilityLevel {
        self.publisher.broker().reliability_level()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[async_trait::async_trait]
impl BrokerOnlyRecoveryTransport for IggyBrokerDelivery {
    async fn verify_recovery_route(&self, route: &str) -> Result<()> {
        if route != self.route {
            return Err(rustok_core::Error::Validation(
                "outbox broker recovery route mismatch".into(),
            ));
        }
        self.publisher.broker().verify_admitted_route().await
    }
}
