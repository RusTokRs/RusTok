//! Native composition of the selected historical broker-only drain.
use crate::{IggyBrokerDelivery, IggyCutover, IggyModuleDelivery, OutboxRelay};
use async_trait::async_trait;
use rustok_api::PortError;
use rustok_core::events::{EventBus, EventTransport};
use rustok_iggy::IggyTransport;
use rustok_outbox_ports::*;
use sea_orm::DatabaseConnection;
use std::{sync::Arc, time::Duration};
use tokio::sync::watch;

type Stop = watch::Receiver<bool>;

#[derive(Default)]
pub struct NativeOutboxHistoricalFactory;

struct NativeHistoricalRoute {
    db: DatabaseConnection,
    identity: HistoricalRouteIdentity,
    target: Arc<IggyBrokerDelivery>,
    listeners: EventBus,
    decorate: DeliveryDecorator<dyn EventTransport>,
}

fn error(error: rustok_core::Error) -> PortError {
    match error {
        rustok_core::Error::Validation(message) => {
            PortError::validation("outbox.historical_validation", message)
        }
        other => PortError::unavailable("outbox.historical_delivery_failed", other.to_string()),
    }
}

impl OutboxHistoricalFactory for NativeOutboxHistoricalFactory {
    type Database = DatabaseConnection;
    type Broker = IggyTransport;
    type Listener = EventBus;
    type Target = dyn EventTransport;
    type Stop = Stop;

    fn historical_route(
        &self,
        db: &Self::Database,
        broker: Arc<Self::Broker>,
        listeners: Self::Listener,
        decorate: DeliveryDecorator<Self::Target>,
        policy: &RelayConfig,
    ) -> Result<HistoricalRouteRuntime<Stop>, PortError> {
        policy.validate()?;
        let identity =
            HistoricalRouteIdentity::for_fingerprint(broker.admitted_route_fingerprint())?;
        let target = Arc::new(IggyBrokerDelivery::new(broker, "server-iggy-broker"));
        if target.delivery_route() != identity.target {
            return Err(PortError::conflict(
                "outbox.historical_route_mismatch",
                "native broker route differs from admitted identity",
            ));
        }
        let relay = OutboxRelay::new_broker_only(db.clone(), target.clone())
            .with_delivery_route(identity.target.clone())
            .with_config(policy.clone());
        let delivery = NativeHistoricalRoute {
            db: db.clone(),
            identity: identity.clone(),
            target,
            listeners,
            decorate,
        };
        Ok(HistoricalRouteRuntime {
            identity,
            policy: policy.clone(),
            relay: Arc::new(relay),
            delivery: Arc::new(delivery),
        })
    }
}

#[async_trait]
impl OutboxHistoricalRoutePort for NativeHistoricalRoute {
    type Stop = Stop;
    async fn group(&self) -> Result<String, PortError> {
        let group = IggyCutover::module_group(&self.db, &self.target)
            .await
            .map_err(error)?;
        validate_historical_group(&group)?;
        Ok(group)
    }
    async fn initialize(&self, group: &str) -> Result<(), PortError> {
        validate_historical_group(group)?;
        IggyCutover::new(&self.db, &self.identity.source, &self.target, group)
            .map_err(error)?
            .ensure_initialized()
            .await
            .map_err(error)
    }
    async fn open(
        &self,
        scope: &HistoricalTopicScope,
    ) -> Result<HistoricalCursorRuntime<Stop>, PortError> {
        scope.validate()?;
        if scope.route != self.identity {
            return Err(PortError::conflict(
                "outbox.historical_route_mismatch",
                "cursor requested for a different historical route",
            ));
        }
        let cursor = IggyModuleDelivery::open_with_delivery(
            self.db.clone(),
            &self.target,
            &scope.topic,
            &scope.group,
            &scope.event_types,
            self.listeners.clone(),
            |target| (self.decorate)(target),
        )
        .await
        .map_err(error)?;
        Ok(HistoricalCursorRuntime {
            scope: scope.clone(),
            cursor: Box::new(cursor),
        })
    }
}

#[async_trait]
impl OutboxHistoricalCursorPort for IggyModuleDelivery {
    type Stop = Stop;
    async fn poll_next_until_stop(
        &mut self,
        receive_timeout: Duration,
        stop: &mut Stop,
    ) -> Result<bool, PortError> {
        IggyModuleDelivery::poll_next_until_stop(self, receive_timeout, stop)
            .await
            .map_err(error)
    }
    async fn reconcile(&self) -> Result<(), PortError> {
        IggyModuleDelivery::reconcile(self)
            .await
            .map(|_| ())
            .map_err(error)
    }
    async fn shutdown(&self) -> Result<(), PortError> {
        IggyModuleDelivery::shutdown(self).await.map_err(error)
    }
}
