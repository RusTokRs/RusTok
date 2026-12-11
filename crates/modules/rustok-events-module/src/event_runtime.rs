//! Delivery runtime value and canonical route composition.
use std::sync::Arc;

use rustok_core::events::{EventBus, EventTransport};
#[cfg(feature = "iggy-worker")]
use rustok_iggy::{IggyConfig, IggyTransport};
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
            let publisher =
                publisher.ok_or_else(|| "Iggy journal is not initialized".to_string())?;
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

/// Wait for a cancellation-safe consumer receive, never for a handler or ACK.
/// The outer option denotes stop; the receive result (including idle or
/// transport errors) is preserved while admission remains open.
#[cfg(feature = "iggy-worker")]
pub async fn receive_delivery_until_stop<T>(
    stop: &mut tokio::sync::watch::Receiver<bool>,
    receive: impl std::future::Future<Output = T>,
) -> Option<T> {
    if !rustok_runtime::may_admit_next_worker_operation(stop) {
        return None;
    }
    let result = tokio::select! {
        biased;
        _ = stop.wait_for(|stopped| *stopped) => return None,
        result = receive => result,
    };
    rustok_runtime::may_admit_next_worker_operation(stop).then_some(result)
}

/// Open one admitted connector for the delivery graph. A stop before
/// admission prevents connecting; once started, connector setup must settle
/// instead of being cancelled midway through broker or topology creation.
/// `None` denotes shutdown, not a transport failure or permission to fall back.
#[cfg(feature = "iggy-worker")]
pub async fn open_iggy_transport(
    config: IggyConfig,
    stop: &tokio::sync::watch::Receiver<bool>,
) -> rustok_core::Result<Option<Arc<IggyTransport>>> {
    if !rustok_runtime::may_admit_next_worker_operation(stop) {
        return Ok(None);
    }
    let broker = Arc::new(IggyTransport::new(config).await?);
    if !rustok_runtime::may_admit_next_worker_operation(stop) {
        shutdown_unpublished_iggy(Some(&broker)).await;
        return Ok(None);
    }
    Ok(Some(broker))
}

/// Compensate an unsuccessful bootstrap before publishing the connector.
/// The host still owns normal shutdown of an already registered graph.
#[cfg(feature = "iggy-worker")]
pub async fn shutdown_unpublished_iggy(transport: Option<&Arc<IggyTransport>>) {
    let Some(transport) = transport else {
        return;
    };
    const GRACE: std::time::Duration = std::time::Duration::from_secs(5);
    match tokio::time::timeout(GRACE, transport.shutdown()).await {
        Ok(Ok(())) => {}
        Ok(Err(_)) => tracing::warn!(
            failure_code = "event_runtime_unpublished_iggy_shutdown_failed",
            "Failed to shut down unpublished Iggy transport"
        ),
        Err(_) => tracing::warn!(
            failure_code = "event_runtime_unpublished_iggy_shutdown_timeout",
            "Unpublished Iggy transport shutdown exceeded startup cleanup grace"
        ),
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
        route: IggyModuleDeliveryRoute::Outbox {
            target,
            legacy_route,
        },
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
    async fn receive_admission_preserves_idle_and_error_results() {
        let (_signal, mut stop) = tokio::sync::watch::channel(false);
        let idle: Option<Option<u32>> =
            receive_delivery_until_stop(&mut stop, async { None }).await;
        assert_eq!(idle, Some(None));
        let error =
            receive_delivery_until_stop(&mut stop, async { Err::<(), _>("receive failed") }).await;
        assert_eq!(error, Some(Err("receive failed")));
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn receive_admission_rechecks_stop_after_ready_delivery() {
        let (signal, mut stop) = tokio::sync::watch::channel(false);
        let received = receive_delivery_until_stop(&mut stop, async {
            signal.send(true).unwrap();
            42
        })
        .await;
        assert_eq!(received, None);
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn receive_admission_does_not_poll_after_stop_or_channel_close() {
        let (signal, mut stop) = tokio::sync::watch::channel(true);
        let received: Option<()> =
            receive_delivery_until_stop(&mut stop, async { panic!("receive after stop") }).await;
        assert_eq!(received, None);
        drop(signal);
        let (signal, mut stop) = tokio::sync::watch::channel(false);
        drop(signal);
        let received: Option<()> =
            receive_delivery_until_stop(&mut stop, async { panic!("receive after close") }).await;
        assert_eq!(received, None);
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn stopped_iggy_bootstrap_does_not_attempt_connector_setup() {
        let (_signal, stop) = tokio::sync::watch::channel(true);
        let mut config = IggyConfig::default();
        config.topology.stream_name.clear();
        // Invalid configuration would fail if setup were actually attempted.
        assert!(open_iggy_transport(config, &stop).await.unwrap().is_none());
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn closed_stop_channel_does_not_admit_connector_setup() {
        let (signal, stop) = tokio::sync::watch::channel(false);
        drop(signal);
        let mut config = IggyConfig::default();
        config.topology.stream_name.clear();
        assert!(open_iggy_transport(config, &stop).await.unwrap().is_none());
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn active_iggy_bootstrap_propagates_configuration_failure() {
        let (_signal, stop) = tokio::sync::watch::channel(false);
        let mut config = IggyConfig::default();
        config.topology.stream_name.clear();
        let error = open_iggy_transport(config, &stop).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Iggy stream name must not be empty")
        );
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
                    check_without_publisher(&runtime(profile))
                        .await
                        .unwrap_err()
                        .contains("not supported by this worker build")
                );
            }
        }
    }

    #[cfg(feature = "outbox-worker")]
    #[tokio::test]
    async fn outbox_readiness_does_not_require_an_iggy_publisher() {
        assert!(
            check_without_publisher(&runtime(EventDeliveryProfile::Outbox))
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn fallback_is_never_ready_even_on_the_outbox_profile() {
        let mut runtime = runtime(EventDeliveryProfile::Outbox);
        runtime.relay_fallback_active = true;
        assert!(
            check_without_publisher(&runtime)
                .await
                .unwrap_err()
                .contains("fallback-to-memory")
        );
    }
}
