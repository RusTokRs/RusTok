//! Delivery runtime value and canonical route composition.
use std::sync::Arc;

use rustok_core::events::{EventBus, EventTransport};
#[cfg(feature = "profile-control")]
use rustok_iggy::IggyTransport;
#[cfg(feature = "profile-control")]
use rustok_outbox::{IggyBrokerDelivery, OutboxRelay};
#[cfg(feature = "profile-control")]
use sea_orm::DatabaseConnection;

use crate::EventDeliveryProfile;
#[cfg(feature = "iggy-worker")]
use crate::iggy_module_delivery_worker::IggyJournalPublisherConfig;
#[cfg(feature = "profile-control")]
use crate::iggy_module_delivery_worker::{IggyModuleDeliveryConfig, IggyModuleDeliveryRoute};
#[cfg(feature = "outbox-worker")]
use crate::outbox_relay_worker::RelayRuntimeConfig;
#[cfg(feature = "outbox-worker")]
use crate::outbox_retention_worker::OutboxRetentionRuntimeConfig;
use crate::outbox_retention_worker::OwnerReceiptRetentionRuntimeConfig;

#[derive(Clone)]
pub struct EventRuntime {
    pub delivery_profile: EventDeliveryProfile,
    #[cfg(feature = "iggy-worker")]
    pub iggy_mode: Option<rustok_iggy::config::IggyMode>,
    pub transport: Arc<dyn EventTransport>,
    /// Events accepted by the configured transport are delivered to module listeners on this bus.
    /// This is deliberately separate from the outbound publisher bus to avoid relay-to-outbox loops.
    pub listener_bus: EventBus,
    #[cfg(feature = "outbox-worker")]
    pub relay_config: Option<RelayRuntimeConfig>,
    /// Present when delivered-event retention is enabled for this deployment.
    #[cfg(feature = "outbox-worker")]
    pub outbox_retention: Option<OutboxRetentionRuntimeConfig>,
    /// Shared command-receipt maintenance when the delivery path is standalone Iggy.
    pub owner_receipt_retention: Option<OwnerReceiptRetentionRuntimeConfig>,
    pub channel_capacity: usize,
    pub relay_fallback_active: bool,
}

impl EventRuntime {
    #[cfg(feature = "outbox-publisher")]
    pub fn outbox_queue_observer(
        &self,
        db: &sea_orm::DatabaseConnection,
    ) -> Option<crate::OutboxQueueObserver> {
        crate::OutboxQueueObserver::for_transport(db, self.transport.as_ref())
    }

    pub async fn check_transport_readiness(
        &self,
        #[cfg(feature = "iggy-worker")] publisher: Option<&IggyJournalPublisherConfig>,
    ) -> std::result::Result<(), String> {
        if self.relay_fallback_active {
            return Err(
                "event relay target is degraded: fallback-to-memory mode is active".to_string(),
            );
        }
        if !self.delivery_profile.worker_is_compiled() {
            return Err(format!(
                "Events delivery profile '{}' is not supported by this worker build",
                self.delivery_profile.as_str()
            ));
        }

        #[cfg(feature = "iggy-worker")]
        if self.delivery_profile == EventDeliveryProfile::Iggy {
            let publisher = publisher.ok_or_else(|| "Iggy journal is not initialized".to_string())?;
            return crate::check_iggy_publisher_readiness(
                &publisher.transport,
                &publisher.replication,
                &publisher.broker,
            )
            .await;
        }
        Ok(())
    }
}

/// Compose the historical broker-only drain and its matching consumer from
/// the same target. This does not open a second connector or select a new
/// steady-state delivery profile.
#[cfg(feature = "profile-control")]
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
            #[cfg(feature = "iggy-worker")]
            iggy_mode: None,
            transport: Arc::new(MemoryTransport::with_capacity(8)),
            listener_bus: MemoryTransport::with_capacity(8).event_bus(),
            #[cfg(feature = "outbox-worker")]
            relay_config: None,
            #[cfg(feature = "outbox-worker")]
            outbox_retention: None,
            owner_receipt_retention: None,
            channel_capacity: 8,
            relay_fallback_active: false,
        }
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn iggy_readiness_requires_the_composed_publisher() {
        let runtime = runtime(EventDeliveryProfile::Iggy);
        assert_eq!(
            runtime.check_transport_readiness(None).await.unwrap_err(),
            "Iggy journal is not initialized",
        );
    }

    async fn check_without_publisher(runtime: &EventRuntime) -> std::result::Result<(), String> {
        #[cfg(feature = "iggy-worker")]
        {
            runtime.check_transport_readiness(None).await
        }
        #[cfg(not(feature = "iggy-worker"))]
        {
            runtime.check_transport_readiness().await
        }
    }

    #[tokio::test]
    async fn unsupported_worker_profiles_are_never_ready() {
        for profile in [
            EventDeliveryProfile::Outbox,
            EventDeliveryProfile::Iggy,
            EventDeliveryProfile::OutboxIggy,
        ] {
            if !profile.worker_is_compiled() {
                assert!(
                    check_without_publisher(&runtime(profile)).await.unwrap_err()
                        .contains("not supported by this worker build")
                );
            }
        }
    }

    #[cfg(feature = "outbox-worker")]
    #[tokio::test]
    async fn outbox_readiness_does_not_require_an_iggy_publisher() {
        assert!(check_without_publisher(&runtime(EventDeliveryProfile::Outbox)).await.is_ok());
    }

    #[tokio::test]
    async fn fallback_is_never_ready_even_on_the_outbox_profile() {
        let mut runtime = runtime(EventDeliveryProfile::Outbox);
        runtime.relay_fallback_active = true;
        assert!(
            check_without_publisher(&runtime).await.unwrap_err()
                .contains("fallback-to-memory")
        );
    }
}
