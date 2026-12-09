//! Delivery runtime value and canonical route composition.
use std::sync::Arc;

use rustok_core::{Result, events::{EventBus, EventTransport}};
use rustok_iggy::{IggyTransport, postgres_journal::{JOURNAL_MODULE_GROUP, PostgresEventJournal, PostgresJournalTransport}};
use rustok_outbox::{IggyBrokerDelivery, OutboxRelay};
use sea_orm::DatabaseConnection;

use crate::{EventDeliveryProfile, IggyJournalSettings};
use crate::iggy_module_delivery_worker::{IggyJournalPublisherConfig, IggyModuleDeliveryConfig, IggyModuleDeliveryRoute};
use crate::outbox_relay_worker::RelayRuntimeConfig;
use crate::outbox_retention_worker::{OutboxRetentionRuntimeConfig, OwnerReceiptRetentionRuntimeConfig};

#[derive(Clone)]
pub struct EventRuntime {
    pub delivery_profile: EventDeliveryProfile,
    pub iggy_mode: Option<rustok_iggy::config::IggyMode>,
    pub transport: Arc<dyn EventTransport>,
    /// Events accepted by the configured transport are delivered to module listeners on this bus.
    /// This is deliberately separate from the outbound publisher bus to avoid relay-to-outbox loops.
    pub listener_bus: EventBus,
    pub relay_config: Option<RelayRuntimeConfig>,
    /// Present when delivered-event retention is enabled for this deployment.
    pub outbox_retention: Option<OutboxRetentionRuntimeConfig>,
    /// Shared command-receipt maintenance when the delivery path is standalone Iggy.
    pub owner_receipt_retention: Option<OwnerReceiptRetentionRuntimeConfig>,
    pub channel_capacity: usize,
    pub relay_fallback_active: bool,
}

impl EventRuntime {
    pub fn outbox_queue_observer(
        &self,
        db: &sea_orm::DatabaseConnection,
    ) -> Option<crate::OutboxQueueObserver> {
        crate::OutboxQueueObserver::for_transport(db, self.transport.as_ref())
    }

    pub async fn check_transport_readiness(
        &self,
        publisher: Option<&IggyJournalPublisherConfig>,
    ) -> std::result::Result<(), String> {
        if self.relay_fallback_active {
            return Err(
                "event relay target is degraded: fallback-to-memory mode is active".to_string(),
            );
        }
        if self.delivery_profile != EventDeliveryProfile::Iggy {
            return Ok(());
        }

        let publisher = publisher.ok_or_else(|| "Iggy journal is not initialized".to_string())?;
        crate::check_iggy_publisher_readiness(
            &publisher.transport,
            &publisher.replication,
            &publisher.broker,
        )
        .await
    }
}

/// Construct the journal writer; broker admission remains a separate step.
pub fn journal_transport(
    db: &DatabaseConnection,
    settings: &IggyJournalSettings,
) -> Result<Arc<PostgresJournalTransport>> {
    Ok(Arc::new(PostgresJournalTransport::new(
        db.clone(),
        PostgresEventJournal::new(&settings.slot)?,
    )?))
}

/// Compose the canonical module consumer route for standalone Iggy.
pub fn journal_module_delivery(
    db: &DatabaseConnection,
    broker: Arc<IggyTransport>,
    listeners: EventBus,
    decorate: impl Fn(Arc<dyn EventTransport>) -> Arc<dyn EventTransport> + Send + Sync + 'static,
) -> IggyModuleDeliveryConfig {
    IggyModuleDeliveryConfig {
        db: db.clone(),
        route: IggyModuleDeliveryRoute::Journal {
            broker,
            group: JOURNAL_MODULE_GROUP.into(),
        },
        listeners,
        decorate: Arc::new(decorate),
    }
}

/// Preserve the established local delivery identity across restarts.
pub fn local_outbox_relay(
    db: &DatabaseConnection,
    target: Arc<dyn EventTransport>,
) -> OutboxRelay {
    OutboxRelay::new(db.clone(), target).with_delivery_route("server-local")
}

/// Compose the historical broker-only drain and its matching consumer from
/// the same target. This does not open a second connector or select a new
/// steady-state delivery profile.
pub fn legacy_iggy_relay(
    db: &DatabaseConnection,
    broker: Arc<IggyTransport>,
    listeners: EventBus,
    decorate: impl Fn(Arc<dyn EventTransport>) -> Arc<dyn EventTransport> + Send + Sync + 'static,
) -> (OutboxRelay, IggyModuleDeliveryConfig) {
    let legacy_route = format!("server-iggy-fanout:{}", broker.admitted_route_fingerprint());
    let target = Arc::new(IggyBrokerDelivery::new(broker, "server-iggy-broker"));
    let route = target.delivery_route().to_owned();
    let relay = OutboxRelay::new_broker_only(db.clone(), target.clone()).with_delivery_route(route);
    let delivery = IggyModuleDeliveryConfig {
        db: db.clone(),
        route: IggyModuleDeliveryRoute::Outbox { target, legacy_route },
        listeners,
        decorate: Arc::new(decorate),
    };
    (relay, delivery)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_core::events::MemoryTransport;

    fn runtime(profile: EventDeliveryProfile) -> EventRuntime {
        EventRuntime {
            delivery_profile: profile,
            iggy_mode: None,
            transport: Arc::new(MemoryTransport::with_capacity(8)),
            listener_bus: MemoryTransport::with_capacity(8).event_bus(),
            relay_config: None,
            outbox_retention: None,
            owner_receipt_retention: None,
            channel_capacity: 8,
            relay_fallback_active: false,
        }
    }

    #[tokio::test]
    async fn iggy_readiness_requires_the_composed_publisher() {
        let runtime = runtime(EventDeliveryProfile::Iggy);
        assert_eq!(
            runtime.check_transport_readiness(None).await.unwrap_err(),
            "Iggy journal is not initialized",
        );
    }

    #[tokio::test]
    async fn fallback_is_never_ready_even_on_the_outbox_profile() {
        let mut runtime = runtime(EventDeliveryProfile::Outbox);
        runtime.relay_fallback_active = true;
        assert!(
            runtime.check_transport_readiness(None).await.unwrap_err()
                .contains("fallback-to-memory")
        );
    }
}
